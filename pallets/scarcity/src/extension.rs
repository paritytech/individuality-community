// This file is part of Substrate.

// Copyright (C) Parity Technologies (UK) Ltd.
// SPDX-License-Identifier: Apache-2.0

// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
// 	http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

//! Scarcity transaction extension.
//!
//! # Runtime ordering
//!
//! [`AsScarcity`] changes a signed origin into [`Origin::Nft`] during validation. Following
//! Coinage's purse model, runtime integrators must place it with the origin modifiers, **before**
//! `frame_system::AuthorizeCall`, signed-account checks, and transaction payment:
//!
//! ```text
//! AsScarcity -> AuthorizeCall -> ... -> CheckNonce -> ... -> ChargeAssetTxPayment
//! ```
//!
//! The account checks deliberately see a non-system origin and skip it, so an NFT-only purse needs
//! neither a System account nor a balance. [`AsScarcity`] consumes the NFT during preparation to
//! prevent concurrent use. Successful and failed dispatches both increment the state nonce. A
//! failed dispatch also restores the NFT and applies a temporary backoff lock.
//!
//! Payment is what the ordering turns on: transaction payment reads the signer from a system
//! origin, so it charges nothing once this extension has replaced one, and a purse-key call is
//! free for that reason alone. An integrator placing this extension after payment instead makes a
//! balance-less purse unable to transact.
//!
//! # Replay
//!
//! An authorization specifies the instance it expects at the signer's purse key, and the state
//! nonce it expects on that instance. Anyone who has seen the transaction can submit it while both
//! still match. Every dispatch increments the nonce, which retires the authorizations signed for
//! the old state. A pledge is a dispatch under the nonce and retires it like a transfer. An
//! authorization that never executes stays valid, so callers should sign mortal transactions.
//!
//! # Feeless move budget
//!
//! An instance carries [`Config::MaximumMoves`] feeless moves and spends one per authorized
//! transfer or pledge. Once they are gone only a paid move can move it, and that move sets the
//! count back to zero. The holder's paid move is [`Call::transfer_by_holder`], signed without this
//! extension. Burns stay feeless throughout, because they free storage.
//!
//! # Pledges
//!
//! While a pledge has effect, this extension refuses the holder's transfer and burn with
//! [`CustomInvalidity::Pledged`]. The pool drops such a transaction rather than keep it: the
//! pledge can end by a seize or a release, which advance the state nonce the transaction names,
//! or by expiry, after which the holder submits again.
//!
//! # Delegates
//!
//! [`AsScarcityInfo::AsDelegate`] authorizes [`Call::seize_feeless`] for the delegate of a pledge
//! with effect. The delegate signs with its own key, which need not hold an NFT, and names the
//! pledged instance and its state nonce like a holder does. [`Config::DelegateSigners`] decides
//! which signers act as the delegate account the pledge stores. The NFT leaves the holder's key
//! during preparation, as for a holder's transfer. Validation runs every check dispatch makes
//! against the same state, so only an exhausted state nonce fails dispatch. A failed dispatch
//! restores the NFT under the next state nonce and locks no key: the holder did not sign, and the
//! delegate's key is not the one that holds the NFT. The last state nonce cannot advance, so the
//! restore leaves it and the same transaction validates again. An instance reaches that nonce
//! only after 2^64 dispatches. A backoff lock on the holder's key does not stop the delegate, and
//! a successful seize removes it.

use crate::{pallet::*, weights::WeightInfo, Config, DelegateSigners, Nft, NftOf, Transferability};
use codec::{Decode, DecodeWithMemTracking, Encode};
use core::marker::PhantomData;
use frame_support::{
	pallet_prelude::{Get, TransactionSource},
	traits::{IsSubType, OriginTrait, UnixTime},
	weights::Weight,
	CloneNoBound, DebugNoBound, DefaultNoBound, EqNoBound, PartialEqNoBound,
};
use scale_info::TypeInfo;
use sp_runtime::{
	traits::{
		DispatchInfoOf, Implication, PostDispatchInfoOf, TransactionExtension, ValidateResult,
	},
	transaction_validity::{InvalidTransaction, TransactionValidityError, ValidTransaction},
	DispatchResult,
};

/// The Scarcity authorization requested by this extension.
#[derive(
	Encode,
	Decode,
	TypeInfo,
	EqNoBound,
	CloneNoBound,
	PartialEqNoBound,
	DecodeWithMemTracking,
	DebugNoBound,
)]
pub enum AsScarcityInfo {
	/// Authorize a transfer, burn or pledge using the NFT's current purse-key state.
	AsNft {
		/// The permanent instance expected at the purse key.
		instance: InstanceId,
		/// The ownership-state revision expected for that instance.
		state_nonce: u64,
	},
	/// Authorize a fee-less seize of a pledged instance by the pledge's delegate.
	AsDelegate {
		/// The pledged instance to seize.
		instance: InstanceId,
		/// The ownership-state revision expected for that instance.
		state_nonce: u64,
	},
}

/// An error reported while validating [`AsScarcity`].
#[repr(u8)]
pub enum CustomInvalidity {
	/// The purse-key authorization must begin with a signed origin.
	OriginToAsNftMustBeSigned = 0,
	/// The purse key is temporarily locked after a failed dispatch.
	NftTemporarilyLocked = 1,
	/// The purse key has no NFT to authorize the requested action.
	NoNft = 2,
	/// The transfer destination equals the current purse key.
	TransferToSelf = 3,
	/// The transfer destination already holds an NFT.
	DestinationOccupied = 4,
	/// The purse key holds a different instance or ownership-state revision.
	NftStateMismatch = 5,
	/// The instance is bound to its purse key and cannot be transferred by its holder.
	Soulbound = 6,
	/// The instance names an item definition that cannot be read, so its transferability is
	/// unknown. Reported separately from [`Self::Soulbound`] because the cause is broken state
	/// rather than a property of the token.
	UnknownItem = 7,
	/// The instance has spent its feeless moves. A paid move refills them: the holder's
	/// [`Call::transfer_by_holder`], or the pledgee's seize while a pledge has effect.
	MovesExhausted = 8,
	/// The instance carries a pledge with effect, so its holder cannot move or burn it.
	Pledged = 9,
	/// The instance already carries a pledge with effect.
	AlreadyPledged = 10,
	/// The pledge must end in the future and within [`Config::MaxPledgeDuration`].
	PledgeExpiry = 11,
	/// The pledge names the holder's own purse key.
	PledgeToSelf = 12,
	/// The signer is not the delegate of a pledge with effect on the instance.
	NotDelegate = 13,
}

impl From<CustomInvalidity> for TransactionValidityError {
	fn from(value: CustomInvalidity) -> Self {
		InvalidTransaction::Custom(value as u8).into()
	}
}

/// What an authorized purse-key call asks of the NFT.
enum Action<'a, AccountId> {
	Transfer { to: &'a AccountId },
	Burn,
	Pledge { to: &'a AccountId, until: u64 },
}

/// Information carried from validation to preparation.
pub enum Val<T: Config + Send + Sync> {
	NotUsing,
	UsingNft { owner: T::AccountId, instance: InstanceId, state_nonce: u64 },
	Seizing { holder: T::AccountId, instance: InstanceId, state_nonce: u64 },
}

/// Information carried from preparation to post-dispatch.
pub enum Pre<T: Config + Send + Sync> {
	NotUsing,
	UsingNft { owner: T::AccountId, nft: NftOf<T> },
	Seizing { holder: T::AccountId, nft: NftOf<T> },
}

/// Purse-key authorization for Scarcity transfers, burns and pledges, and for a delegate's seize.
///
/// An authorization names the permanent instance and its ownership-state nonce. The instance
/// identifier prevents an authorization from acting on a different NFT if a purse key is reused,
/// while the state nonce invalidates it if the same instance is moved away and later returned.
/// Like Coinage, failed dispatch restores the same purse state behind a temporary lock rather than
/// consuming a System account nonce.
///
/// Runtime ordering is security-critical: place this extension before
/// `frame_system::AuthorizeCall`, signed-account checks, and transaction payment. See the
/// [module-level ordering requirements](crate::extension#runtime-ordering).
#[derive(
	Encode,
	Decode,
	TypeInfo,
	EqNoBound,
	CloneNoBound,
	PartialEqNoBound,
	DefaultNoBound,
	DecodeWithMemTracking,
	DebugNoBound,
)]
#[scale_info(skip_type_params(T))]
pub struct AsScarcity<T: Config + Send + Sync>(Option<AsScarcityInfo>, PhantomData<T>);

impl<T: Config + Send + Sync> AsScarcity<T> {
	/// Create an extension. `None` is the identity extension for ordinary transactions.
	pub fn new(explicit: Option<AsScarcityInfo>) -> Self {
		Self(explicit, PhantomData)
	}

	/// Refuse an instance its holder may not move.
	///
	/// Neither refusal can come good: transferability is fixed when the item is defined, and an
	/// instance never outlives its definition, so every retry would earn a longer lock. They are
	/// told apart because they send a caller looking in different places.
	fn check_transferable(nft: &NftOf<T>) -> Result<(), TransactionValidityError> {
		match Pallet::<T>::transferability_of(nft) {
			Ok(Transferability::Transferable) => Ok(()),
			Ok(Transferability::Soulbound) => Err(CustomInvalidity::Soulbound.into()),
			Err(_) => Err(CustomInvalidity::UnknownItem.into()),
		}
	}

	/// Refuse an instance that has spent its feeless moves.
	///
	/// Permanent for this transaction: the paid move that refills the budget also increments the
	/// state nonce the authorization names.
	fn check_moves(nft: &NftOf<T>) -> Result<(), TransactionValidityError> {
		if nft.moves >= T::MaximumMoves::get() {
			return Err(CustomInvalidity::MovesExhausted.into());
		}
		Ok(())
	}

	/// Order a purse-key transaction by how long its instance has rested, and let one
	/// transaction act on each state of the instance.
	fn validity(nft: &NftOf<T>, now: u64) -> ValidTransaction {
		let priority = now.saturating_sub(nft.last_moved).min(T::MaxTransferPriority::get());
		ValidTransaction::with_tag_prefix("Scarcity")
			.and_provides((nft.instance, nft.state_nonce))
			.priority(priority)
			.into()
	}

	/// Authorize the delegate's fee-less seize of `instance` into `to`.
	fn validate_seize(
		mut origin: <T as frame_system::Config>::RuntimeOrigin,
		to: &T::AccountId,
		instance: InstanceId,
		state_nonce: u64,
	) -> ValidateResult<Val<T>, <T as frame_system::Config>::RuntimeCall> {
		let Some(frame_system::Origin::<T>::Signed(signer)) = origin.as_system_ref() else {
			return Err(CustomInvalidity::OriginToAsNftMustBeSigned.into());
		};
		let signer = signer.clone();
		let now = T::UnixTime::now().as_secs();
		// A contract's instance carries no pledge, so only a purse key can hold one to seize.
		let holder = match Instances::<T>::get(instance).ok_or(CustomInvalidity::NoNft)? {
			Location::Purse(holder) => holder,
			Location::Contract { .. } => return Err(CustomInvalidity::NotDelegate.into()),
		};
		let nft = NftsByOwner::<T>::get(&holder).ok_or(CustomInvalidity::NoNft)?;
		if nft.instance != instance || nft.state_nonce != state_nonce {
			return Err(CustomInvalidity::NftStateMismatch.into());
		}
		// The origin carries the account the pledge stores, which dispatch compares with the
		// pledge again.
		let delegate = Pallet::<T>::live_pledge(&nft, now)
			.and_then(|pledge| pledge.delegate.clone())
			.filter(|delegate| T::DelegateSigners::is_signer(delegate, &signer))
			.ok_or(CustomInvalidity::NotDelegate)?;
		if to == &holder {
			return Err(CustomInvalidity::TransferToSelf.into());
		}
		if Pallet::<T>::destination_of(to).is_err() {
			return Err(CustomInvalidity::DestinationOccupied.into());
		}
		Self::check_transferable(&nft)?;
		Self::check_moves(&nft)?;
		let validity = Self::validity(&nft, now);
		origin.set_caller_from(Origin::Delegate { delegate, holder: holder.clone(), nft });
		Ok((validity, Val::Seizing { holder, instance, state_nonce }, origin))
	}

	/// Take the NFT at `owner`'s key if it is still `instance` at `state_nonce`.
	///
	/// Dispatch assumes the source key is empty. Taking the NFT here prevents same-block double
	/// use and lets post-dispatch restore the exact pre-state if dispatch fails.
	fn take_nft(
		owner: &T::AccountId,
		instance: InstanceId,
		state_nonce: u64,
	) -> Result<NftOf<T>, TransactionValidityError> {
		NftsByOwner::<T>::try_mutate_exists(owner, |maybe_nft| {
			let nft = maybe_nft.as_ref().ok_or(CustomInvalidity::NoNft)?;
			if nft.instance != instance || nft.state_nonce != state_nonce {
				return Err(CustomInvalidity::NftStateMismatch.into());
			}
			Ok(maybe_nft.take().expect("NFT existence checked above; qed"))
		})
	}

	fn failed_dispatch_lock(previous: Option<LockInfo>) -> LockInfo {
		let retries = previous.map(|lock| lock.retries.saturating_add(1)).unwrap_or(1);
		let exponent = retries.saturating_sub(1);
		let multiplier = 2u64.saturating_pow(u32::from(exponent).min(63));
		LockInfo {
			retries,
			until: T::UnixTime::now()
				.as_secs()
				.saturating_add(multiplier.saturating_mul(T::LockPeriod::get())),
		}
	}
}

impl<T: Config + Send + Sync> TransactionExtension<<T as frame_system::Config>::RuntimeCall>
	for AsScarcity<T>
{
	const IDENTIFIER: &'static str = "AsScarcity";
	type Implicit = ();
	type Val = Val<T>;
	type Pre = Pre<T>;

	fn weight(&self, call: &<T as frame_system::Config>::RuntimeCall) -> Weight {
		match (self.0.as_ref(), call.is_sub_type()) {
			(
				Some(AsScarcityInfo::AsNft { .. }),
				Some(Call::<T>::transfer { .. }) |
				Some(Call::<T>::burn {}) |
				Some(Call::<T>::pledge { .. }),
			) => T::WeightInfo::as_scarcity_pipeline(),
			(Some(AsScarcityInfo::AsDelegate { .. }), Some(Call::<T>::seize_feeless { .. })) =>
				T::WeightInfo::as_scarcity_delegate_pipeline(),
			_ => Weight::zero(),
		}
	}

	fn validate(
		&self,
		mut origin: <T as frame_system::Config>::RuntimeOrigin,
		call: &<T as frame_system::Config>::RuntimeCall,
		_info: &DispatchInfoOf<<T as frame_system::Config>::RuntimeCall>,
		_len: usize,
		_self_implicit: Self::Implicit,
		_inherited_implication: &impl Implication,
		_source: TransactionSource,
	) -> ValidateResult<Self::Val, <T as frame_system::Config>::RuntimeCall> {
		if let Some(AsScarcityInfo::AsDelegate { instance, state_nonce }) = self.0.as_ref() {
			return match call.is_sub_type() {
				Some(Call::<T>::seize_feeless { to }) =>
					Self::validate_seize(origin, to, *instance, *state_nonce),
				_ => Ok((ValidTransaction::default(), Val::NotUsing, origin)),
			};
		}
		let action = match call.is_sub_type() {
			Some(Call::<T>::transfer { to }) => Action::Transfer { to },
			Some(Call::<T>::burn {}) => Action::Burn,
			Some(Call::<T>::pledge { to, until }) => Action::Pledge { to, until: *until },
			_ => return Ok((ValidTransaction::default(), Val::NotUsing, origin)),
		};
		let Some(AsScarcityInfo::AsNft { instance, state_nonce }) = self.0.as_ref() else {
			return Ok((ValidTransaction::default(), Val::NotUsing, origin));
		};

		let Some(frame_system::Origin::<T>::Signed(owner)) = origin.as_system_ref() else {
			return Err(CustomInvalidity::OriginToAsNftMustBeSigned.into());
		};
		let owner = owner.clone();
		let now = T::UnixTime::now().as_secs();
		if let Some(lock) = Locked::<T>::get(&owner) {
			if lock.until > now {
				return Err(CustomInvalidity::NftTemporarilyLocked.into());
			}
		}
		let nft = NftsByOwner::<T>::get(&owner).ok_or(CustomInvalidity::NoNft)?;
		if nft.instance != *instance || nft.state_nonce != *state_nonce {
			return Err(CustomInvalidity::NftStateMismatch.into());
		}
		// Pre-validate every condition dispatch checks, so ordinary user error is rejected at the
		// pool and never reaches dispatch, where a failure triggers the backoff lock. The
		// dispatch-time checks remain for genuine same-block races. Mirrors coinage's
		// `validate_transfer` pattern.
		let live_pledge = Pallet::<T>::live_pledge(&nft, now).is_some();
		match action {
			Action::Transfer { to } => {
				// First, so a caller learns of the pledge rather than of a destination problem
				// that would not let the transfer through either.
				if live_pledge {
					return Err(CustomInvalidity::Pledged.into());
				}
				if to == &owner {
					return Err(CustomInvalidity::TransferToSelf.into());
				}
				if Pallet::<T>::destination_of(to).is_err() {
					return Err(CustomInvalidity::DestinationOccupied.into());
				}
				Self::check_transferable(&nft)?;
				Self::check_moves(&nft)?;
			},
			Action::Burn =>
				if live_pledge {
					return Err(CustomInvalidity::Pledged.into());
				},
			Action::Pledge { to, until } => {
				if to == &owner {
					return Err(CustomInvalidity::PledgeToSelf.into());
				}
				Self::check_transferable(&nft)?;
				if until <= now || until > now.saturating_add(T::MaxPledgeDuration::get()) {
					return Err(CustomInvalidity::PledgeExpiry.into());
				}
				if live_pledge {
					return Err(CustomInvalidity::AlreadyPledged.into());
				}
				Self::check_moves(&nft)?;
			},
		}
		let validity = Self::validity(&nft, now);
		origin.set_caller_from(Origin::Nft { owner: owner.clone(), nft });
		Ok((
			validity,
			Val::UsingNft { owner, instance: *instance, state_nonce: *state_nonce },
			origin,
		))
	}

	fn prepare(
		self,
		val: Self::Val,
		_origin: &<T as frame_system::Config>::RuntimeOrigin,
		_call: &<T as frame_system::Config>::RuntimeCall,
		_info: &DispatchInfoOf<<T as frame_system::Config>::RuntimeCall>,
		_len: usize,
	) -> Result<Self::Pre, TransactionValidityError> {
		match val {
			Val::NotUsing => Ok(Pre::NotUsing),
			Val::UsingNft { owner, instance, state_nonce } => {
				let nft = Self::take_nft(&owner, instance, state_nonce)?;
				Ok(Pre::UsingNft { owner, nft })
			},
			Val::Seizing { holder, instance, state_nonce } => {
				let nft = Self::take_nft(&holder, instance, state_nonce)?;
				Ok(Pre::Seizing { holder, nft })
			},
		}
	}

	fn post_dispatch_details(
		pre: Self::Pre,
		_info: &DispatchInfoOf<<T as frame_system::Config>::RuntimeCall>,
		_post_info: &PostDispatchInfoOf<<T as frame_system::Config>::RuntimeCall>,
		_len: usize,
		result: &DispatchResult,
	) -> Result<Weight, TransactionValidityError> {
		match pre {
			Pre::NotUsing => {},
			Pre::UsingNft { owner, nft } =>
				if result.is_err() {
					// The next state nonce retires the failed transaction, so nobody resubmits it
					// when the lock expires. A nonce at the maximum stays put, where dispatch fails
					// anyway.
					let state_nonce = nft.state_nonce.saturating_add(1);
					NftsByOwner::<T>::insert(&owner, Nft { state_nonce, ..nft });
					Locked::<T>::insert(
						&owner,
						Self::failed_dispatch_lock(Locked::<T>::get(&owner)),
					);
				} else {
					Locked::<T>::remove(&owner);
				},
			// See the module documentation on why a failed seize locks no key.
			Pre::Seizing { holder, nft } =>
				if result.is_err() {
					let state_nonce = nft.state_nonce.saturating_add(1);
					NftsByOwner::<T>::insert(&holder, Nft { state_nonce, ..nft });
				} else {
					Locked::<T>::remove(&holder);
				},
		}
		Ok(Weight::zero())
	}
}
