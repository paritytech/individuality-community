// Copyright (C) Parity Technologies (UK) Ltd.
// This file is part of Individuality.
// SPDX-License-Identifier: Apache-2.0
//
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

import { AccountId, Binary, Enum, type SS58String } from "polkadot-api";

import { blake2b } from "@noble/hashes/blake2";
import type { PeopleApi, Submit, Sudo, Untyped } from "./chain.ts";

/**
 * The granularity of the chain's clock, in seconds.
 *
 * Every game deadline is compared against `UnixTime::now()`, the block timestamp. On this network
 * that timestamp advances in 24-second jumps. Four parachain blocks share a value, then it steps.
 * A phase is measured in ticks of this size, not in blocks.
 */
export const CLOCK_TICK = 24;

/**
 * Game phase durations in seconds, expressed in whole clock ticks.
 *
 * A phase must fit the offchain worker's pace. The worker submits at most one step per block. Each
 * step lands a block or two later. The deadline it races moves one tick at a time.
 *
 * The shuffle is the tight phase. `end_registration` alone costs two blocks after
 * `registration_ends`. `advance_shuffle` must then finish before
 * `game_play_time - post_shuffle_margin`, or the game is cancelled. The shuffle gets the most
 * ticks.
 *
 * The production values are 300/60/30/600/60, set by `GamePhaseDurations` in the People runtime.
 * They make one game take 17.5 minutes. A `GAME_PHASE_*` override trades run time against headroom.
 */
export const PHASES = {
  registration: Number(process.env.GAME_PHASE_REGISTRATION ?? 5 * CLOCK_TICK),
  shuffle: Number(process.env.GAME_PHASE_SHUFFLE ?? 10 * CLOCK_TICK),
  post_shuffle_margin: Number(process.env.GAME_PHASE_MARGIN ?? 2 * CLOCK_TICK),
  reporting: Number(process.env.GAME_PHASE_REPORTING ?? 5 * CLOCK_TICK),
  player_process: Number(process.env.GAME_PHASE_PLAYER_PROCESS ?? 5 * CLOCK_TICK),
};

export type Phases = typeof PHASES;

/** `PHASES` with the shuffle and the player process at the chain's floor, `MinStepPhaseDuration`. */
export const floorPhases = (minimum: number): Phases => ({
  ...PHASES,
  shuffle: minimum,
  player_process: minimum,
});

/** How far before `game_play_time` a game's registration may open. */
export const leadTime = (phases: Phases) => phases.registration + phases.shuffle + phases.post_shuffle_margin;

/** The shortest distance `schedule_games` accepts between two consecutive play times. */
export const minSpacing = (phases: Phases) => leadTime(phases) + phases.reporting + phases.player_process;

export const LEAD_TIME = leadTime(PHASES);
export const MIN_SPACING = minSpacing(PHASES);

/**
 * Extra spacing on top of `MIN_SPACING`.
 *
 * `schedule_games` accepts games that touch exactly. `new_game` then rejects the second one. It
 * requires the registration start to be strictly in the future. At the minimum spacing the previous
 * game ends exactly on it. The slack also absorbs the player-process steps, which run a few blocks
 * past `game_play_time + reporting`.
 */
export const SPACING_SLACK = 90;

/**
 * Reads `MinStepPhaseDuration`, the shortest shuffle and player process the chain accepts.
 */
export async function readMinStepPhaseDuration(api: PeopleApi): Promise<number> {
  try {
    return Number(await api.constants.Game.MinStepPhaseDuration());
  } catch {
    console.warn(`  runtime has no Game.MinStepPhaseDuration constant, assuming ${2 * CLOCK_TICK}s`);
    return 2 * CLOCK_TICK;
  }
}

/** The distance between consecutive play times used by this suite. */
export const SPACING = MIN_SPACING + SPACING_SLACK;

/**
 * Headroom between reading the clock and `start_game` running, for the first game of a batch.
 *
 * `new_game` drops a schedule whose registration start has passed, with `OutdatedGameSetup`. Only
 * the first game is exposed to that. The clock is read. The schedule transaction is submitted. It
 * must then finalize. The offchain worker starts the game only after that. The chain starts later
 * games itself as soon as the previous one ends. They need only `SPACING_SLACK`.
 */
export const FIRST_GAME_MARGIN = 120;

/** How far ahead of `now` the first game of a batch is placed. */
export const FIRST_OFFSET = LEAD_TIME + FIRST_GAME_MARGIN;

/** Any 65 bytes. The game only stores this identifier for the players to find each other. */
const IDENTIFIER_KEY = Binary.toHex(new Uint8Array(65).fill(0x42));

const blake2_256 = (input: Uint8Array) => blake2b(input, { dkLen: 32 });

/**
 * The alias of the lite person that invites `account` in `signUp`. A lite person invites one
 * account, ever, so each account has its own lite person, whose alias is the bytes of the account.
 */
const liteAlias = (account: SS58String) => Binary.toHex(AccountId().enc(account));

/**
 * The context of the score pallet, as `indiv_pallet_score::Pallet::score_context` builds it.
 *
 * The preimage is `"product/peopl." ++ network_suffix ++ "/"` and the expanded suffix of index 0:
 * the index as a little-endian `u32`, then the first 28 bytes of `blake2_256("product-account-index")`.
 *
 * The network suffix is chain storage, so this reads it from the chain instead of using the
 * `Score.score_context` constant, which the metadata computes from the state it came from.
 */
async function scoreContext(api: PeopleApi): Promise<string> {
  const networkSuffix: Uint8Array = await api.query.NetworkSuffix.NetworkSuffix.getValue({ at: "best" });
  const suffix = new Uint8Array(32);
  suffix.set(blake2_256(Binary.fromText("product-account-index")).slice(0, 28), 4);
  const preimage = [
    ...Binary.fromText("product/peopl."),
    ...networkSuffix,
    ...Binary.fromText("/"),
    ...suffix,
  ];
  return Binary.toHex(blake2_256(Uint8Array.from(preimage)));
}

/**
 * Sets the phase durations.
 */
export async function setPhases(api: PeopleApi, sudo: Sudo, minimum: number, phases = PHASES): Promise<void> {
  for (const [name, seconds] of [
    ["GAME_PHASE_SHUFFLE", phases.shuffle],
    ["GAME_PHASE_PLAYER_PROCESS", phases.player_process],
  ] as const) {
    if (seconds < minimum) {
      throw new Error(
        `${name} is ${seconds}s, below the ${minimum}s the chain requires (MinStepPhaseDuration)`,
      );
    }
  }
  await sudo(api.tx.Game.set_game_phases({ phases }).decodedCall, "Game.set_game_phases");
}

/**
 * Play times for `count` games under `phases`. The first sits `FIRST_GAME_MARGIN` past the lead time
 * ahead of `from`. The rest follow at the minimum spacing plus `slack`.
 */
export function playTimes(from: number, count: number, phases = PHASES, slack = SPACING_SLACK): number[] {
  const first = from + leadTime(phases) + FIRST_GAME_MARGIN;
  const spacing = minSpacing(phases) + slack;
  return Array.from({ length: count }, (_value, index) => first + index * spacing);
}

/**
 * Queues one game per play time. One player per group is enough on a `TESTNET` runtime.
 *
 * `tenureClaimWindow` is the number of seconds before play in which a player claims tenure
 * credits. Zero takes no tenure claims.
 */
export async function scheduleGames(
  api: PeopleApi,
  sudo: Sudo,
  times: number[],
  tenureClaimWindow = 0,
): Promise<void> {
  const games_schedules = times.map(game_play_time => ({
    game_play_time,
    rounds: 1,
    max_group_size: 3,
    airdrops: [],
    tenure_claim_window: tenureClaimWindow,
  }));
  await sudo(
    api.tx.Game.schedule_games({ games_schedules }).decodedCall,
    `Game.schedule_games(${times.join(", ")})`,
  );
}

/**
 * Signs `account` up for the game that is currently in its registration phase. `submit` signs as `account`.
 *
 * An active player signs up with `sign_up_with_account`. A new or archived account needs a lite invite,
 * which root dispatches with a lite alias origin in the score context.
 */
export async function signUp(api: PeopleApi, submit: Submit, sudo: Sudo, account: SS58String): Promise<void> {
  if ((await api.query.Game.Players.getValue(Enum("Account", account), { at: "best" })) !== undefined) {
    await submit(
      api.tx.Game.sign_up_with_account({ identifier_key: IDENTIFIER_KEY, airdrops: undefined }),
      "Game.sign_up_with_account",
    );
    return;
  }
  // The game checks only the context of a lite alias, so `revision` and `ring` are placeholders.
  const origin = Enum("LiteAlias", {
    revision: 0,
    ring: 0,
    ca: { alias: liteAlias(account), context: await scoreContext(api) },
  });
  const liteInvite = api.tx.Game.sign_up_with_account_lite_invite({
    account,
    identifier_key: IDENTIFIER_KEY,
    airdrops: undefined,
  });
  await sudo(
    api.tx.Utility.dispatch_as_fallible({
      as_origin: Enum("PeopleLite", origin),
      call: liteInvite.decodedCall,
    }).decodedCall,
    "Game.sign_up_with_account_lite_invite",
  );
}

/** Sets the tenures at which a tenure claim earns one more credit. */
export async function setTenureThresholds(api: PeopleApi, sudo: Sudo, thresholds: number[]): Promise<void> {
  await sudo(
    api.tx.Game.set_tenure_thresholds({ thresholds }).decodedCall,
    `Game.set_tenure_thresholds([${thresholds.join(", ")}])`,
  );
}

/** Claims the signer's tenure credits for the current game. */
export async function claimTenureCredits(api: PeopleApi, submit: Submit): Promise<Untyped> {
  return submit(api.tx.Game.claim_tenure_credits(), "Game.claim_tenure_credits");
}

/**
 * Sends the report of a player that is alone in its group, for a game of one round.
 *
 * The report lists no co-player, so it casts no vote. A player who reports and receives no vote
 * attends.
 */
export async function reportAlone(api: PeopleApi, submit: Submit): Promise<void> {
  await submit(api.tx.Game.report({ full_report: [[]] }), "Game.report");
}
