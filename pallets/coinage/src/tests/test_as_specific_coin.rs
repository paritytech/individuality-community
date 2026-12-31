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

use crate::{extension::AsCoinageInfo, mock::*, pallet::CustomInvalidity, *};
use codec::Encode;

const COIN: Coin = Coin { instance_id: TEST_INSTANCE_ID, value: 3, age: 2 };

#[test]
fn transfer_with_the_held_coin_succeeds() {
	new_test_ext().execute_with(|| {
		let signer = 1;
		let dest = 2;
		CoinsByOwner::<Test>::insert(signer, COIN);

		let call = crate::Call::transfer { to: dest };
		let ext = build_signed_as_specific_coin_ext(signer, call, COIN.instance_id, COIN.value);
		assert_eq!(Executive::apply_extrinsic(ext), Ok(Ok(())));

		assert!(!CoinsByOwner::<Test>::contains_key(signer));
		assert_eq!(CoinsByOwner::<Test>::get(dest), Some(Coin { age: COIN.age + 1, ..COIN }));
	});
}

#[test]
fn split_with_the_held_coin_succeeds() {
	new_test_ext().execute_with(|| {
		let signer = 1;
		let dests = vec![2, 3];
		CoinsByOwner::<Test>::insert(signer, COIN);

		let split_into = vec![(COIN.value - 1, dests.clone().try_into().unwrap())];
		let call = crate::Call::split { split_into: split_into.try_into().unwrap() };
		let ext = build_signed_as_specific_coin_ext(signer, call, COIN.instance_id, COIN.value);
		assert_eq!(Executive::apply_extrinsic(ext), Ok(Ok(())));

		assert!(!CoinsByOwner::<Test>::contains_key(signer));
		for dest in dests {
			assert_eq!(
				CoinsByOwner::<Test>::get(dest),
				Some(Coin { value: COIN.value - 1, age: COIN.age + 1, ..COIN })
			);
		}
	});
}

#[test]
fn transaction_is_invalid_when_the_instance_or_the_value_differs() {
	new_test_ext().execute_with(|| {
		let signer = 1;
		let dest = 2;
		CoinsByOwner::<Test>::insert(signer, COIN);

		let other_coins = [(COIN.instance_id + 1, COIN.value), (COIN.instance_id, COIN.value - 1)];
		for (instance_id, value) in other_coins {
			let call = crate::Call::transfer { to: dest };
			let ext = build_signed_as_specific_coin_ext(signer, call, instance_id, value);
			assert_invalid(ext, CustomInvalidity::UnexpectedCoin);
		}

		assert_eq!(CoinsByOwner::<Test>::get(signer), Some(COIN));
		assert!(!CoinsByOwner::<Test>::contains_key(dest));
		assert!(!LockedCoins::<Test>::contains_key(signer));
	});
}

#[test]
fn transaction_is_invalid_when_the_account_holds_no_coin() {
	new_test_ext().execute_with(|| {
		let call = crate::Call::transfer { to: 2 };
		let ext = build_signed_as_specific_coin_ext(1, call, COIN.instance_id, COIN.value);
		assert_invalid(ext, CustomInvalidity::NoCoin);
	});
}

#[test]
fn transaction_is_invalid_after_another_key_holder_replaces_the_coin() {
	new_test_ext().execute_with(|| {
		// The payer and the payee both hold the key of `shared`.
		let shared = 1;
		let payee = 2;
		let payer = 3;
		let payer_small = 4;
		let small_coin = Coin { value: COIN.value - 2, ..COIN };
		CoinsByOwner::<Test>::insert(shared, COIN);
		CoinsByOwner::<Test>::insert(payer_small, small_coin);

		let claim = build_signed_as_specific_coin_ext(
			shared,
			crate::Call::transfer { to: payee },
			COIN.instance_id,
			COIN.value,
		);
		let blind_claim =
			build_signed_as_coin_ext(shared, crate::Call::transfer { to: payee }, true);

		// The payer takes the coin back and puts a smaller coin in the account.
		let take_back = build_signed_as_coin_ext(shared, crate::Call::transfer { to: payer }, true);
		assert_eq!(Executive::apply_extrinsic(take_back), Ok(Ok(())));
		let replace =
			build_signed_as_coin_ext(payer_small, crate::Call::transfer { to: shared }, true);
		assert_eq!(Executive::apply_extrinsic(replace), Ok(Ok(())));
		let replaced_coin = Coin { age: small_coin.age + 1, ..small_coin };
		assert_eq!(CoinsByOwner::<Test>::get(shared), Some(replaced_coin));

		assert_invalid(claim, CustomInvalidity::UnexpectedCoin);
		assert_eq!(CoinsByOwner::<Test>::get(shared), Some(replaced_coin));
		assert!(!CoinsByOwner::<Test>::contains_key(payee));

		// The same call without an expected coin moves the smaller coin.
		assert_eq!(Executive::apply_extrinsic(blind_claim), Ok(Ok(())));
		assert_eq!(
			CoinsByOwner::<Test>::get(payee),
			Some(Coin { age: replaced_coin.age + 1, ..replaced_coin })
		);
	});
}

#[test]
fn new_variant_keeps_the_encoding_of_as_coin() {
	assert_eq!(AsCoinageInfo::<Test>::AsCoin.encode(), vec![0]);
	let Coin { instance_id, value, .. } = COIN;
	assert_eq!(
		AsCoinageInfo::<Test>::AsSpecificCoin { instance_id, value }.encode(),
		[vec![6], instance_id.encode(), value.encode()].concat()
	);
}
