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

//! indiv-pallet-score computes the personhood threshold at the start of an attendance report
//! session. Before the first session of a chain, an account that signed up for a game and never
//! attended one cannot register as a person.

use super::*;
use frame_support::assert_ok;
use indiv_pallet_game::{GameScheduleOf, GameState};
use indiv_pallet_score::{PersonhoodThreshold, PersonhoodThresholdSchedule};
use sp_runtime::DispatchError;

/// The number of blocks after which a cancelled game must be removed.
const MAX_CANCELLING_BLOCKS: u32 = 100;

/// Registers the lite person `lite_pair` and binds the account of `player` to their alias in the
/// score context.
fn bind_player_to_lite_person(lite_pair: &sr25519::Pair, player: &sr25519::Pair) {
	let lite_secret = register_lite_person_for_integration(lite_pair);
	let set_alias = indiv_pallet_people_lite::Call::<Runtime>::set_alias_account {
		account: pair_to_account_id(player),
		valid_at_block: frame_system::Pallet::<Runtime>::block_number(),
	};
	let uxt = build_as_lite_alias_with_proof_ext(&lite_secret, score_context(), set_alias.into());
	Executive::apply_extrinsic(uxt)
		.expect("the alias setup transaction is valid")
		.expect("the alias setup dispatch succeeds");
}

/// Signs `player` up for the current game with a lite invite.
///
/// A lite person must have bound `player` to their alias in the score context, see
/// [`bind_player_to_lite_person`].
fn exec_lite_invite(player: &sr25519::Pair, identifier_key: [u8; 65]) {
	let lite_invite = indiv_pallet_game::Call::<Runtime>::sign_up_with_account_lite_invite {
		account: pair_to_account_id(player),
		identifier_key,
		airdrops: None,
	};
	let uxt = build_people_lite_auth_ext(
		player,
		indiv_pallet_people_lite::PeopleLiteAuthData::AsLiteAliasWithAccount,
		lite_invite.into(),
	);
	Executive::apply_extrinsic(uxt)
		.expect("the lite invite transaction is valid")
		.expect("the lite invite dispatch succeeds");
}

/// Schedules one game and advances to the start of its registration phase.
fn open_game_registration() -> GameScheduleOf<Runtime> {
	reduce_game_phase_durations();
	let now = (pallet_timestamp::Now::<Runtime>::get() / 1000) as u32;
	let schedule = indiv_pallet_game::GameSchedule {
		game_play_time: now + IN_BETWEEN_GAMES,
		rounds: 1,
		max_group_size: 2,
		airdrops: Default::default(),
		tenure_claim_window: 0,
	};
	assert_ok!(Game::schedule_games(RuntimeOrigin::root(), vec![schedule.clone()]));
	advance_until_time(GameTimes::<Runtime>::registration_start(&schedule));
	schedule
}

/// Signs up the account of a new lite person for a new game. Returns the account, which holds no
/// funds and has a score of zero, and the schedule of the game.
fn sign_up_new_player() -> (sr25519::Pair, GameScheduleOf<Runtime>) {
	let lite_pair = sr25519::Pair::from_seed(&[80u8; 32]);
	let player = sr25519::Pair::from_seed(&[81u8; 32]);
	bind_player_to_lite_person(&lite_pair, &player);
	let schedule = open_game_registration();
	exec_lite_invite(&player, [0u8; 65]);

	let participant = indiv_pallet_score::Participants::<Runtime>::get(AccountOrPerson::Account(
		pair_to_account_id(&player),
	))
	.expect("the player is a participant");
	assert_eq!(participant.score, 0);

	(player, schedule)
}

/// Submits `Score::register` from `player` with a new key. Returns the dispatch result.
fn try_register(player: &sr25519::Pair) -> Result<(), DispatchError> {
	let secret = create_unique_secret();
	let member = Crypto::member_from_secret(&secret);
	let msg = (b"pop register using", pair_to_account_id(player)).encode();
	let proof = Crypto::sign(&secret, &msg[..]).unwrap();
	let register = indiv_pallet_score::Call::<Runtime>::register { key: Some((member, proof)) };
	Executive::apply_extrinsic(build_signed_as_participant_ext(player, register.into()))
		.expect("the register transaction is valid")
}

/// On a new chain the personhood threshold has no value. A player with a score of zero cannot
/// register during the registration phase of the first game. The first session then computes the
/// threshold from the schedule.
#[test]
fn player_that_never_attended_cannot_register_before_the_first_session() {
	new_test_ext().execute_with(|| {
		assert!(!PersonhoodThreshold::<Runtime>::exists());
		let (player, schedule) = sign_up_new_player();

		assert_eq!(
			try_register(&player),
			Err(indiv_pallet_score::Error::<Runtime>::HasNotReachedPersonhood.into())
		);

		// The shuffle starts the first session before the game begins. No person exists, so the
		// first tier of the schedule applies.
		advance_until_time(GameTimes::<Runtime>::game_play_time(&schedule));
		let game = indiv_pallet_game::Game::<Runtime>::get().expect("the game is ongoing");
		assert!(matches!(game.state, GameState::Reporting { .. }));
		let first_tier = PersonhoodThresholdSchedule::<Runtime>::get()[0].score_threshold;
		assert_eq!(PersonhoodThreshold::<Runtime>::try_get(), Ok(first_tier));
	});
}

/// A cancelled game starts no session. The personhood threshold still has no value after it, and
/// a player with a score of zero still cannot register.
#[test]
fn player_that_never_attended_cannot_register_after_a_cancelled_game() {
	new_test_ext().execute_with(|| {
		let (player, _) = sign_up_new_player();

		assert_ok!(Game::cancel_game(RuntimeOrigin::root()));
		for _ in 0..MAX_CANCELLING_BLOCKS {
			if indiv_pallet_game::Game::<Runtime>::get().is_none() {
				break;
			}
			advance_block();
		}
		assert!(indiv_pallet_game::Game::<Runtime>::get().is_none(), "the game is removed");

		assert!(!PersonhoodThreshold::<Runtime>::exists());
		assert_eq!(
			try_register(&player),
			Err(indiv_pallet_score::Error::<Runtime>::HasNotReachedPersonhood.into())
		);
	});
}
