// Copyright (C) Parity Technologies (UK) Ltd.
// This file is part of Individuality.
// SPDX-License-Identifier: Apache-2.0

// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
// http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

//! Scarcity purse transactions through the production `TxExtensionV1` pipeline.

use frame_support::{
	assert_ok,
	dispatch::GetDispatchInfo,
	traits::{
		fungibles::{Create, Inspect, Mutate},
		Currency, Get, UnixTime,
	},
};
use next_asset_hub_paseo_runtime::{
	Assets, Balances, PgasAdmin, PgasAssetId, PgasMinBalance, Runtime, RuntimeCall, RuntimeOrigin,
	Scarcity, TxExtensionV1, INDIVIDUALITY_EXTENSION_VERSION,
};
use pallet_revive::{AddressMapper, Code, ExecConfig, TransactionLimits};
use parachains_common::AccountId;
use polkadot_runtime_common::claims as pallet_claims;
use sp_runtime::{
	generic::Era,
	traits::{DispatchTransaction, Zero},
	transaction_validity::{InvalidTransaction, TransactionValidityError},
	BuildStorage,
};

fn scarcity_tx_extension(nonce: u32, state_nonce: u64) -> TxExtensionV1 {
	purse_tx_extension(
		nonce,
		// Names the NFT `scarcity_purse_test_state` seeds, at the same state nonce.
		Some(indiv_pallet_scarcity::extension::AsScarcityInfo::AsNft { instance: 0, state_nonce }),
	)
}

/// A purse-signed transaction with `as_scarcity` in the origin slot.
///
/// `ChargePGAS` keeps its PGAS path, as it does in every decoded extrinsic.
fn purse_tx_extension(
	nonce: u32,
	as_scarcity: Option<indiv_pallet_scarcity::extension::AsScarcityInfo>,
) -> TxExtensionV1 {
	TxExtensionV1::from((
		(
			(),
			pallet_verify_signature::VerifySignature::<Runtime>::Disabled,
			indiv_pallet_scarcity::extension::AsScarcity::<Runtime>::new(as_scarcity),
			frame_system::AuthorizeCall::<Runtime>::new(),
			indiv_pallet_pgas::AsPgas::<Runtime>::new(None),
			indiv_pallet_dotns_gateway::AsDotnsGateway::<Runtime>::new(None),
		),
		indiv_pallet_origin_restriction::RestrictOrigin::<Runtime>::new(true),
		frame_system::CheckNonZeroSender::<Runtime>::new(),
		frame_system::CheckSpecVersion::<Runtime>::new(),
		frame_system::CheckTxVersion::<Runtime>::new(),
		frame_system::CheckGenesis::<Runtime>::new(),
		frame_system::CheckEra::<Runtime>::from(Era::Immortal),
		frame_system::CheckNonce::<Runtime>::from(nonce),
		frame_system::CheckWeight::<Runtime>::new(),
		pallet_pgas_allowance::ChargePGAS::<
			Runtime,
			pallet_asset_conversion_tx_payment::ChargeAssetTxPayment<Runtime>,
		>::from(pallet_asset_conversion_tx_payment::ChargeAssetTxPayment::<Runtime>::from(
			0, None,
		)),
		pallet_claims::PrevalidateAttests::<Runtime>::new(),
		(
			frame_metadata_hash_extension::CheckMetadataHash::<Runtime>::new(false),
			pallet_revive::evm::tx_extension::SetOrigin::<Runtime>::default(),
		),
	))
}

fn scarcity_purse_test_state(state_nonce: u64) -> (sp_io::TestExternalities, AccountId) {
	let storage = frame_system::GenesisConfig::<Runtime>::default().build_storage().unwrap();
	let mut ext = sp_io::TestExternalities::from(storage);
	let from = AccountId::from([1u8; 32]);
	ext.execute_with(|| {
		frame_system::Pallet::<Runtime>::set_block_number(1);
		pallet_timestamp::Pallet::<Runtime>::set_timestamp(1_000);
		indiv_pallet_scarcity::NftsByOwner::<Runtime>::insert(
			&from,
			indiv_pallet_scarcity::Nft {
				instance: 0,
				collection: 0,
				item: 0,
				minted_at: 0,
				last_moved: 0,
				state_nonce,
				moves: 0,
				pledge: None,
			},
		);
		indiv_pallet_scarcity::Instances::<Runtime>::insert(
			0,
			indiv_pallet_scarcity::Location::Purse(from.clone()),
		);
		// The holder transfer resolves its item's transferability, so the definition the
		// instance names has to exist as it would on a chain that minted it.
		indiv_pallet_scarcity::ItemDefs::<Runtime>::insert(
			0,
			0,
			indiv_pallet_scarcity::ItemDefinition {
				supply: 1,
				live_supply: 1,
				metadata_count: 0,
				deposit: 0,
				transferability: indiv_pallet_scarcity::Transferability::Transferable,
			},
		);
	});
	(ext, from)
}

/// An NFT-only purse key — no balance, no System account — can send a feeless transfer
/// through the full extension pipeline. This pins the security-critical ordering of
/// `AsScarcity` within `TxExtensionV1`.
#[test]
fn nft_only_purse_without_system_account_can_transfer() {
	let (mut ext, from) = scarcity_purse_test_state(0);
	ext.execute_with(|| {
		let to = AccountId::from([2u8; 32]);
		assert!(Balances::free_balance(&from).is_zero());
		assert_eq!(frame_system::Pallet::<Runtime>::account_nonce(&from), 0);

		let call = RuntimeCall::Scarcity(indiv_pallet_scarcity::Call::<Runtime>::transfer {
			to: to.clone(),
		});
		let info = call.get_dispatch_info();
		let result = scarcity_tx_extension(0, 0).dispatch_transaction(
			RuntimeOrigin::signed(from.clone()),
			call,
			&info,
			0,
			INDIVIDUALITY_EXTENSION_VERSION,
		);
		assert!(matches!(result, Ok(Ok(_))), "transaction failed: {result:?}");

		assert!(Balances::free_balance(&from).is_zero());
		assert!(!indiv_pallet_scarcity::NftsByOwner::<Runtime>::contains_key(&from));
		assert_eq!(
			indiv_pallet_scarcity::NftsByOwner::<Runtime>::get(&to)
				.map(|nft| (nft.state_nonce, nft.moves)),
			Some((1, 1)),
			"the move lands and spends one of the instance's feeless moves",
		);
	});
}

/// An instance that has spent its budget buys no more block space: the move is refused at
/// validation, before it reaches a block (paritytech/individuality#1270).
///
/// This is what bounds the feeless block space one mint buys. Without it a holder of enough
/// instances fills whole blocks for free.
#[test]
fn a_spent_move_budget_stops_a_feeless_transfer() {
	let (mut ext, from) = scarcity_purse_test_state(0);
	ext.execute_with(|| {
		let spent = <Runtime as indiv_pallet_scarcity::Config>::MaximumMoves::get();
		indiv_pallet_scarcity::NftsByOwner::<Runtime>::mutate(&from, |maybe_nft| {
			maybe_nft.as_mut().expect("the purse holds the seeded NFT").moves = spent;
		});

		let to = AccountId::from([2u8; 32]);
		let call = RuntimeCall::Scarcity(indiv_pallet_scarcity::Call::<Runtime>::transfer {
			to: to.clone(),
		});
		let info = call.get_dispatch_info();
		let result = scarcity_tx_extension(0, 0).dispatch_transaction(
			RuntimeOrigin::signed(from.clone()),
			call,
			&info,
			0,
			INDIVIDUALITY_EXTENSION_VERSION,
		);

		assert_eq!(
			result.unwrap_err(),
			TransactionValidityError::Invalid(InvalidTransaction::Custom(
				indiv_pallet_scarcity::extension::CustomInvalidity::MovesExhausted as u8
			)),
		);
		// Refused at the pool, so the NFT stays put and earns no backoff lock.
		assert!(indiv_pallet_scarcity::NftsByOwner::<Runtime>::contains_key(&from));
		assert!(!indiv_pallet_scarcity::Locked::<Runtime>::contains_key(&from));
	});
}

/// A feeless move into a purse key that already holds an instance is refused at validation as
/// `DestinationOccupied`, so it earns no backoff lock.
#[test]
fn a_feeless_transfer_to_an_occupied_purse_is_refused() {
	let (mut ext, from) = scarcity_purse_test_state(0);
	ext.execute_with(|| {
		let to = AccountId::from([2u8; 32]);
		indiv_pallet_scarcity::NftsByOwner::<Runtime>::insert(
			&to,
			indiv_pallet_scarcity::Nft {
				instance: 1,
				collection: 0,
				item: 0,
				minted_at: 0,
				last_moved: 0,
				state_nonce: 0,
				moves: 0,
				pledge: None,
			},
		);
		let call = RuntimeCall::Scarcity(indiv_pallet_scarcity::Call::<Runtime>::transfer {
			to: to.clone(),
		});
		let info = call.get_dispatch_info();
		let result = scarcity_tx_extension(0, 0).dispatch_transaction(
			RuntimeOrigin::signed(from.clone()),
			call,
			&info,
			0,
			INDIVIDUALITY_EXTENSION_VERSION,
		);

		assert_eq!(
			result.unwrap_err(),
			TransactionValidityError::Invalid(InvalidTransaction::Custom(
				indiv_pallet_scarcity::extension::CustomInvalidity::DestinationOccupied as u8
			)),
		);
		assert_eq!(
			indiv_pallet_scarcity::NftsByOwner::<Runtime>::get(&from).map(|nft| nft.instance),
			Some(0)
		);
		assert!(!indiv_pallet_scarcity::Locked::<Runtime>::contains_key(&from));
	});
}

/// A purse that holds only PGAS pays for the move that refills a spent budget
/// (paritytech/individuality#1270). Without this path an instance is stuck once its feeless
/// moves are gone.
#[test]
fn a_pgas_funded_purse_pays_to_refill_the_move_budget() {
	let (mut ext, from) = scarcity_purse_test_state(0);
	ext.execute_with(|| {
		let spent = <Runtime as indiv_pallet_scarcity::Config>::MaximumMoves::get();
		indiv_pallet_scarcity::NftsByOwner::<Runtime>::mutate(&from, |maybe_nft| {
			maybe_nft.as_mut().expect("the purse holds the seeded NFT").moves = spent;
		});
		// A claim mints PGAS into the purse. It is sufficient, so the purse needs no DOT.
		assert_ok!(<Assets as Create<_>>::create(
			PgasAssetId::get(),
			PgasAdmin::get(),
			true,
			PgasMinBalance::get()
		));
		assert_ok!(<Assets as Mutate<_>>::mint_into(PgasAssetId::get(), &from, 1u128 << 60));
		let pgas_before = <Assets as Inspect<_>>::balance(PgasAssetId::get(), &from);

		let to = AccountId::from([2u8; 32]);
		let call =
			RuntimeCall::Scarcity(indiv_pallet_scarcity::Call::<Runtime>::transfer_by_holder {
				instance: 0,
				to: to.clone(),
			});
		let info = call.get_dispatch_info();
		let result = purse_tx_extension(0, None).dispatch_transaction(
			RuntimeOrigin::signed(from.clone()),
			call,
			&info,
			0,
			INDIVIDUALITY_EXTENSION_VERSION,
		);
		assert!(matches!(result, Ok(Ok(_))), "transaction failed: {result:?}");

		assert!(Balances::free_balance(&from).is_zero());
		assert!(
			<Assets as Inspect<_>>::balance(PgasAssetId::get(), &from) < pgas_before,
			"the purse pays the fee in PGAS",
		);
		assert_eq!(
			indiv_pallet_scarcity::NftsByOwner::<Runtime>::get(&to)
				.map(|nft| (nft.state_nonce, nft.moves)),
			Some((1, 0)),
			"the paid move lands and refills the budget",
		);
	});
}

/// A purse with a spent budget and no funds cannot pay for the move that refills it. The NFT
/// stays put until someone funds the purse.
#[test]
fn an_unfunded_purse_cannot_refill_the_move_budget() {
	let (mut ext, from) = scarcity_purse_test_state(0);
	ext.execute_with(|| {
		let spent = <Runtime as indiv_pallet_scarcity::Config>::MaximumMoves::get();
		indiv_pallet_scarcity::NftsByOwner::<Runtime>::mutate(&from, |maybe_nft| {
			maybe_nft.as_mut().expect("the purse holds the seeded NFT").moves = spent;
		});
		// The PGAS asset exists, so `ChargePGAS` tries its PGAS path before it falls back.
		assert_ok!(<Assets as Create<_>>::create(
			PgasAssetId::get(),
			PgasAdmin::get(),
			true,
			PgasMinBalance::get()
		));

		let to = AccountId::from([2u8; 32]);
		let call =
			RuntimeCall::Scarcity(indiv_pallet_scarcity::Call::<Runtime>::transfer_by_holder {
				instance: 0,
				to: to.clone(),
			});
		let info = call.get_dispatch_info();
		let result = purse_tx_extension(0, None).dispatch_transaction(
			RuntimeOrigin::signed(from.clone()),
			call,
			&info,
			0,
			INDIVIDUALITY_EXTENSION_VERSION,
		);

		assert_eq!(
			result.unwrap_err(),
			TransactionValidityError::Invalid(InvalidTransaction::Payment)
		);
		let nft = indiv_pallet_scarcity::NftsByOwner::<Runtime>::get(&from)
			.expect("the purse keeps the NFT");
		assert_eq!((nft.state_nonce, nft.moves), (0, spent));
		assert_eq!(
			indiv_pallet_scarcity::Instances::<Runtime>::get(0)
				.map(|location| location.holder().clone()),
			Some(from)
		);
		assert!(!indiv_pallet_scarcity::NftsByOwner::<Runtime>::contains_key(&to));
	});
}

/// A failed purse dispatch restores the NFT behind the backoff lock and charges no fee —
/// Coinage's retry model.
#[test]
fn failed_scarcity_transfer_is_feeless_and_retryable_after_lock() {
	// A state nonce at u64::MAX makes the dispatch (not validation) fail on overflow.
	let (mut ext, from) = scarcity_purse_test_state(u64::MAX);
	ext.execute_with(|| {
		let to = AccountId::from([2u8; 32]);
		let call = RuntimeCall::Scarcity(indiv_pallet_scarcity::Call::<Runtime>::transfer {
			to: to.clone(),
		});
		let info = call.get_dispatch_info();
		let result = scarcity_tx_extension(0, u64::MAX).dispatch_transaction(
			RuntimeOrigin::signed(from.clone()),
			call,
			&info,
			0,
			INDIVIDUALITY_EXTENSION_VERSION,
		);
		assert!(matches!(result, Ok(Err(_))), "expected failed dispatch: {result:?}");

		assert!(Balances::free_balance(&from).is_zero());
		// The bumped state nonce saturates at the maximum this purse starts from.
		assert_eq!(
			indiv_pallet_scarcity::NftsByOwner::<Runtime>::get(&from).map(|nft| nft.state_nonce),
			Some(u64::MAX),
		);
		assert!(!indiv_pallet_scarcity::NftsByOwner::<Runtime>::contains_key(&to));
		assert!(indiv_pallet_scarcity::Locked::<Runtime>::contains_key(&from));
	});
}

/// An NFT-only purse pledges fee-less through the full extension pipeline, and from then on the
/// pool refuses its transfer without locking the purse.
#[test]
fn nft_only_purse_pledges_feeless_and_cannot_move_the_pledged_instance() {
	let (mut ext, from) = scarcity_purse_test_state(0);
	ext.execute_with(|| {
		let pledgee = AccountId::from([3u8; 32]);
		let now = <Runtime as indiv_pallet_scarcity::Config>::UnixTime::now().as_secs();
		let cap: u64 = <Runtime as indiv_pallet_scarcity::Config>::MaxPledgeDuration::get();
		let until = now + cap;
		let call = RuntimeCall::Scarcity(indiv_pallet_scarcity::Call::<Runtime>::pledge {
			to: pledgee.clone(),
			until,
		});
		let info = call.get_dispatch_info();
		let result = scarcity_tx_extension(0, 0).dispatch_transaction(
			RuntimeOrigin::signed(from.clone()),
			call,
			&info,
			0,
			INDIVIDUALITY_EXTENSION_VERSION,
		);
		assert!(matches!(result, Ok(Ok(_))), "pledge failed: {result:?}");

		assert!(Balances::free_balance(&from).is_zero(), "a fee-less pledge charges nothing");
		let nft = indiv_pallet_scarcity::NftsByOwner::<Runtime>::get(&from)
			.expect("the pledged instance stays at its holder's key");
		assert_eq!(
			nft.pledge,
			Some(indiv_pallet_scarcity::Pledge { pledgee, until, delegate: None }),
			"the pledge is on the record",
		);
		assert_eq!((nft.state_nonce, nft.moves), (1, 1), "a pledge spends one feeless move");

		let call = RuntimeCall::Scarcity(indiv_pallet_scarcity::Call::<Runtime>::transfer {
			to: AccountId::from([2u8; 32]),
		});
		let info = call.get_dispatch_info();
		let result = scarcity_tx_extension(0, 1).dispatch_transaction(
			RuntimeOrigin::signed(from.clone()),
			call,
			&info,
			0,
			INDIVIDUALITY_EXTENSION_VERSION,
		);
		assert_eq!(
			result.unwrap_err(),
			TransactionValidityError::Invalid(InvalidTransaction::Custom(
				indiv_pallet_scarcity::extension::CustomInvalidity::Pledged as u8
			)),
		);
		assert!(!indiv_pallet_scarcity::Locked::<Runtime>::contains_key(&from));
	});
}

/// The delegate of a pledge, a key with no balance, no System account and no NFT, seizes the
/// pledged instance fee-less through the full extension pipeline.
#[test]
fn a_delegate_without_a_balance_seizes_a_pledged_instance_feeless() {
	let (mut ext, holder) = scarcity_purse_test_state(0);
	ext.execute_with(|| {
		let pledgee = AccountId::from([3u8; 32]);
		let delegate = AccountId::from([4u8; 32]);
		let to = AccountId::from([5u8; 32]);
		let now = <Runtime as indiv_pallet_scarcity::Config>::UnixTime::now().as_secs();
		let call = RuntimeCall::Scarcity(indiv_pallet_scarcity::Call::<Runtime>::pledge {
			to: pledgee.clone(),
			until: now + 1,
		});
		let info = call.get_dispatch_info();
		let result = scarcity_tx_extension(0, 0).dispatch_transaction(
			RuntimeOrigin::signed(holder.clone()),
			call,
			&info,
			0,
			INDIVIDUALITY_EXTENSION_VERSION,
		);
		assert!(matches!(result, Ok(Ok(_))), "pledge failed: {result:?}");
		assert_ok!(indiv_pallet_scarcity::Pallet::<Runtime>::do_set_delegate(
			&pledgee,
			0,
			Some(delegate.clone())
		));

		let call = RuntimeCall::Scarcity(indiv_pallet_scarcity::Call::<Runtime>::seize_feeless {
			to: to.clone(),
		});
		let info = call.get_dispatch_info();
		let result = purse_tx_extension(
			0,
			Some(indiv_pallet_scarcity::extension::AsScarcityInfo::AsDelegate {
				instance: 0,
				state_nonce: 1,
			}),
		)
		.dispatch_transaction(
			RuntimeOrigin::signed(delegate.clone()),
			call,
			&info,
			0,
			INDIVIDUALITY_EXTENSION_VERSION,
		);
		assert!(matches!(result, Ok(Ok(_))), "seize failed: {result:?}");

		assert!(Balances::free_balance(&delegate).is_zero(), "a fee-less seize charges nothing");
		assert!(!frame_system::Account::<Runtime>::contains_key(&delegate));
		assert!(!indiv_pallet_scarcity::NftsByOwner::<Runtime>::contains_key(&holder));
		let nft = indiv_pallet_scarcity::NftsByOwner::<Runtime>::get(&to)
			.expect("the destination holds the seized instance");
		assert_eq!(nft.pledge, None);
		assert_eq!((nft.state_nonce, nft.moves), (2, 2), "the seize spends a feeless move");
	});
}

/// Deploy a contract whose code is a single `STOP`, funded by `deployer`, and return its account.
fn deploy_contract(deployer: &AccountId) -> AccountId {
	let _ = Balances::deposit_creating(deployer, 1u128 << 60);
	assert_ok!(<Assets as Create<_>>::create(PgasAssetId::get(), deployer.clone(), true, 1));
	assert_ok!(<Assets as Mutate<_>>::mint_into(PgasAssetId::get(), deployer, 1u128 << 60));
	// EVM init code that copies the byte after it and returns it as the runtime code: `STOP`.
	let init_code =
		vec![0x60, 0x01, 0x60, 0x0c, 0x60, 0x00, 0x39, 0x60, 0x01, 0x60, 0x00, 0xf3, 0x00];
	let address = pallet_revive::Pallet::<Runtime>::bare_instantiate(
		RuntimeOrigin::signed(deployer.clone()),
		0u32.into(),
		TransactionLimits::WeightAndDeposit {
			weight_limit: frame_support::weights::Weight::from_parts(
				500_000_000_000,
				5 * 1024 * 1024,
			),
			deposit_limit: 1u128 << 50,
		},
		Code::Upload(init_code),
		Vec::new(),
		None,
		&ExecConfig::new_substrate_tx(),
	)
	.result
	.expect("contract instantiates")
	.addr;
	<Runtime as pallet_revive::Config>::AddressMapper::to_account_id(&address)
}

/// A fee-less push lands at a contract that already holds an instance, because the runtime wires
/// `ReviveContracts` and a contract holds any number of instances.
#[test]
fn a_feeless_push_into_a_contract_lands_next_to_what_it_holds() {
	let storage = frame_system::GenesisConfig::<Runtime>::default().build_storage().unwrap();
	sp_io::TestExternalities::from(storage).execute_with(|| {
		frame_system::Pallet::<Runtime>::set_block_number(1);
		pallet_timestamp::Pallet::<Runtime>::set_timestamp(1_000);
		let owner = AccountId::from([9u8; 32]);
		let contract = deploy_contract(&owner);
		let collection = Scarcity::do_create_collection(owner.clone()).expect("collection");
		let item = Scarcity::do_define_item(
			owner.clone(),
			collection,
			indiv_pallet_scarcity::Transferability::Transferable,
			Vec::new(),
		)
		.expect("item");
		let held = Scarcity::do_mint(owner.clone(), collection, item, contract.clone(), Vec::new())
			.expect("mint into the contract");
		let from = AccountId::from([1u8; 32]);
		let pushed = Scarcity::do_mint(owner, collection, item, from.clone(), Vec::new())
			.expect("mint into the purse");

		let call = RuntimeCall::Scarcity(indiv_pallet_scarcity::Call::<Runtime>::transfer {
			to: contract.clone(),
		});
		let info = call.get_dispatch_info();
		let result = purse_tx_extension(
			0,
			Some(indiv_pallet_scarcity::extension::AsScarcityInfo::AsNft {
				instance: pushed,
				state_nonce: 0,
			}),
		)
		.dispatch_transaction(
			RuntimeOrigin::signed(from),
			call,
			&info,
			0,
			INDIVIDUALITY_EXTENSION_VERSION,
		);
		assert!(matches!(result, Ok(Ok(_))), "transaction failed: {result:?}");

		let mut instances = indiv_pallet_scarcity::ContractNfts::<Runtime>::iter_key_prefix((
			&contract, collection,
		))
		.collect::<Vec<_>>();
		instances.sort_unstable();
		assert_eq!(instances, vec![held, pushed]);
		assert_eq!(Scarcity::balance_of(&contract, collection), 2);
		assert!(!indiv_pallet_scarcity::NftsByOwner::<Runtime>::contains_key(&contract));
	});
}
