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

//! Transaction extensions for indiv-pallet-game.
//!
//! The pallet has no sign-up with an invite ticket, which [`GameAsInvited`] authenticated. The
//! extension stays in the transaction extension pipeline as a placeholder, so that a transaction
//! encodes as it did with the extension unused.

use crate::Config;
use codec::{Decode, DecodeWithMemTracking, Encode};
use core::marker::PhantomData;
use frame_support::{
	pallet_prelude::Weight, CloneNoBound, DebugNoBound, DefaultNoBound, EqNoBound, PartialEqNoBound,
};
use scale_info::TypeInfo;
use sp_runtime::{impl_tx_ext_default, traits::TransactionExtension};

/// A type alias to easily access system runtime call.
type RuntimeCallOf<T> = <T as frame_system::Config>::RuntimeCall;

/// The data of an invite ticket in [`GameAsInvited`]. It has no value, so a transaction that
/// contains one does not decode.
#[derive(Clone, Eq, PartialEq, Encode, Decode, TypeInfo, DecodeWithMemTracking, Debug)]
pub enum GameAsInvitedData {}

/// Placeholder transaction extension, which validates nothing and has no weight.
///
/// It encodes as one zero byte, as the unused invite extension did.
#[derive(
	CloneNoBound,
	EqNoBound,
	PartialEqNoBound,
	DefaultNoBound,
	Encode,
	Decode,
	TypeInfo,
	DecodeWithMemTracking,
	DebugNoBound,
)]
#[scale_info(skip_type_params(T))]
pub struct GameAsInvited<T>(Option<GameAsInvitedData>, PhantomData<T>);

impl<T> GameAsInvited<T> {
	/// Creates the placeholder.
	pub fn new() -> Self {
		Self(None, PhantomData)
	}
}

impl<T: Config + Send + Sync> TransactionExtension<RuntimeCallOf<T>> for GameAsInvited<T> {
	const IDENTIFIER: &'static str = "GameAsInvited";
	type Implicit = ();
	type Val = ();
	type Pre = ();

	fn weight(&self, _call: &RuntimeCallOf<T>) -> Weight {
		Weight::zero()
	}

	impl_tx_ext_default!(RuntimeCallOf<T>; validate prepare);
}
