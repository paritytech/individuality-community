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

//! Tests for the runtime's genesis config and migrations.

use crate::{
	paseo_constants::UNITS,
	people::{PlayDepositReason, V2PlayDeposit},
	AccountId, Balance, Balances, Game, PolkadotXcm, Runtime, RuntimeGenesisConfig, System,
};
use frame_support::{
	assert_ok,
	genesis_builder_helper::build_state,
	migrations::SteppedMigration,
	traits::{
		fungible::{InspectHold, Mutate},
		Consideration, GetStorageVersion, StorageVersion,
	},
	weights::WeightMeter,
};
use indiv_pallet_game::{
	migration::v3::{v2, MigrateV2ToV3},
	PlayerCredibility, PlayerRegistration, Players,
};
use indiv_support::identity::AccountOrPerson;
use paseo_runtime_constants::system_parachain::PEOPLE_ID;
use sp_io::TestExternalities;
use sp_runtime::BuildStorage;

fn new_empty_ext() -> TestExternalities {
	let mut ext: TestExternalities = frame_system::GenesisConfig::<Runtime>::default()
		.build_storage()
		.expect("frame system genesis storage builds")
		.into();
	ext.execute_with(|| System::set_block_number(1));
	ext
}

#[test]
fn genesis_config_creates_both_collections() {
	let mut config = crate::RuntimeGenesisConfig::default();
	config.people.create_collection = true;
	config.people_lite.create_collection = true;

	let mut ext: TestExternalities =
		config.build_storage().expect("runtime genesis storage builds").into();
	ext.execute_with(|| {
		assert!(indiv_pallet_people::PeopleCollectionCreated::<Runtime>::get());
		assert!(indiv_pallet_people_lite::LitePeopleCollectionCreated::<Runtime>::get());
	});
}

/// Guards the wiring in `genesis_config_presets.rs`: the flags above are only useful if the
/// shipped presets actually set them.
#[test]
fn genesis_presets_enable_collection_creation() {
	for preset in [sp_genesis_builder::LOCAL_TESTNET_RUNTIME_PRESET, "live"] {
		let json =
			crate::genesis_config_presets::get_preset(&sp_genesis_builder::PresetId::from(preset))
				.unwrap_or_else(|| panic!("preset {preset} exists"));
		let value: serde_json::Value = serde_json::from_slice(&json).expect("preset is valid json");

		assert_eq!(value["people"]["createCollection"], serde_json::Value::Bool(true), "{preset}");
		assert_eq!(
			value["peopleLite"]["createCollection"],
			serde_json::Value::Bool(true),
			"{preset}"
		);
	}
}

#[test]
fn development_preset_skips_collection_creation() {
	let json = crate::genesis_config_presets::get_preset(&sp_genesis_builder::PresetId::from(
		sp_genesis_builder::DEV_RUNTIME_PRESET,
	))
	.expect("development preset exists");
	let value: serde_json::Value = serde_json::from_slice(&json).expect("preset is valid json");

	assert_eq!(value["people"]["createCollection"], serde_json::Value::Bool(false));
	assert_eq!(value["peopleLite"]["createCollection"], serde_json::Value::Bool(false));
}

/// `pallet_xcm`'s trap account migration funds the trap account and keeps old traps claimable.
#[test]
fn pallet_xcm_trap_account_migration_works() {
	parachains_runtimes_test_utils::test_cases::pallet_xcm_trap_account_migration_works::<Runtime>(
		Default::default(),
		PEOPLE_ID,
	)
}

fn merge(base: &mut serde_json::Value, patch: serde_json::Value) {
	match (base, patch) {
		(serde_json::Value::Object(base), serde_json::Value::Object(patch)) =>
			for (k, v) in patch {
				merge(base.entry(k).or_insert(serde_json::Value::Null), v);
			},
		(base, patch) => *base = patch,
	}
}

/// `pallet_xcm` requires the trap account to hold the existential deposit before it traps or
/// claims assets.
#[test]
fn genesis_presets_endow_the_xcm_trap_account() {
	for preset in crate::genesis_config_presets::preset_names() {
		TestExternalities::default().execute_with(|| {
			let patch = crate::genesis_config_presets::get_preset(&preset).expect("preset exists");
			let mut config = serde_json::to_value(RuntimeGenesisConfig::default())
				.expect("the default genesis config serializes");
			merge(&mut config, serde_json::from_slice(&patch).expect("preset is valid json"));

			build_state::<RuntimeGenesisConfig>(
				serde_json::to_vec(&config).expect("the genesis config serializes"),
			)
			.unwrap_or_else(|e| panic!("preset {preset:?} builds: {e}"));
			assert_ok!(PolkadotXcm::try_state_trap_account());
		});
	}
}

type GameMigrationV3 = MigrateV2ToV3<Runtime, V2PlayDeposit, Balance>;

/// A play deposit of storage version 2 is a hold on the native balance of the player. The
/// migration of the game to storage version 3 returns it to the free balance.
#[test]
fn game_migration_v3_releases_the_play_deposit_hold() {
	new_empty_ext().execute_with(|| {
		let account = AccountId::from([1u8; 32]);
		let player = AccountOrPerson::Account(account.clone());
		let funds = 10 * UNITS;
		let deposit_amount = 2 * UNITS;
		Balances::mint_into(&account, funds).expect("the mint succeeds");
		let deposit =
			V2PlayDeposit::new(&account, deposit_amount).expect("the account has the funds");
		assert_eq!(Balances::balance_on_hold(&PlayDepositReason::get(), &account), deposit_amount);
		assert_eq!(Balances::free_balance(&account), funds - deposit_amount);

		StorageVersion::new(2).put::<Game>();
		v2::Players::<Runtime, V2PlayDeposit>::insert(
			&player,
			v2::Player {
				first_game: 3,
				registration: PlayerRegistration::NotRegistered,
				sent_report: false,
				early_attendance_enactment: None,
				yes_person: 0,
				no_not_person: 0,
				expected_max_vote_weight: 0,
				vote_weight: 0,
				credibility: v2::PlayerCredibility::Deposit(deposit),
			},
		);
		// The game of storage version 3 does not decode a player with a deposit.
		assert!(Players::<Runtime>::get(&player).is_none());

		let mut cursor = None;
		loop {
			cursor = GameMigrationV3::step(cursor, &mut WeightMeter::new())
				.expect("an unlimited meter fits every step");
			if cursor.is_none() {
				break;
			}
		}

		assert_eq!(Balances::balance_on_hold(&PlayDepositReason::get(), &account), 0);
		assert_eq!(Balances::free_balance(&account), funds);
		let migrated = Players::<Runtime>::get(&player).expect("the migrated player decodes");
		assert!(matches!(migrated.credibility, PlayerCredibility::Invited));
		assert_eq!(migrated.first_game, 3);
		assert_eq!(Game::on_chain_storage_version(), StorageVersion::new(3));
	});
}

// The benchmarks replace the multi-block migrations of the runtime with mocked ones.
#[cfg(not(feature = "runtime-benchmarks"))]
#[test]
fn game_migration_v3_is_a_multi_block_migration_of_the_runtime() {
	use codec::Encode;
	use frame_support::migrations::SteppedMigrations;

	type Migrations = <Runtime as pallet_migrations::Config>::Migrations;

	let ids = (0..Migrations::len()).filter_map(Migrations::nth_id).collect::<Vec<_>>();
	assert!(ids.contains(&GameMigrationV3::id().encode()));
}
