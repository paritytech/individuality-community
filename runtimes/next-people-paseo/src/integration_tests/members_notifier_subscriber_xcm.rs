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

//! Calls that `MembersSubscriber` on asset hub sends to `MembersNotifier` over XCM.
//!
//! `MembersSubscriber` sends them in a `Transact` with `OriginKind::SovereignAccount`, so they
//! arrive as the signed sovereign account of asset hub.

use super::*;
use crate::{
	people::EnsureSiblingParachain,
	xcm_config::{LocationToAccountId, XcmConfig},
};
use cumulus_pallet_parachain_system::{
	relay_state_snapshot::MessagingStateSnapshot, RelevantMessagingState,
};
use cumulus_primitives_core::{relay_chain::AbridgedHrmpChannel, ParaId};
use frame_support::{assert_noop, assert_ok, traits::EnsureOrigin};
use indiv_pallet_members_notifier::{
	Error as NotifierError, Event as NotifierEvent, LastReplayTime, Subscribers,
};
use indiv_support::traits::{Identifier, PEOPLE_IDENTIFIER};
use paseo_runtime_constants::system_parachain::NEXT_ASSET_HUB_ID;
use sp_keyring::Sr25519Keyring;
use sp_runtime::DispatchError;
use verifiable::ring::RingDomainSize;
use xcm::latest::prelude::*;
use xcm_executor::{
	traits::{ConvertLocation, WeightBounds},
	XcmExecutor,
};

type Weigher = <XcmConfig as xcm_executor::Config>::Weigher;

/// Pallet index of `MembersNotifier` that `MembersSubscriber` on asset hub sends its calls to.
const NOTIFIER_PALLET_INDEX: u8 = 69;

/// A sibling parachain that is not a subscriber.
const OTHER_SIBLING_ID: u32 = 4242;

fn sibling_location(para_id: u32) -> Location {
	Location::new(1, [Parachain(para_id)])
}

/// Returns the account that a `Transact` with `OriginKind::SovereignAccount` from the sibling
/// parachain is dispatched as.
fn sovereign_account(para_id: u32) -> AccountId {
	LocationToAccountId::convert_location(&sibling_location(para_id))
		.expect("a sibling parachain has a sovereign account")
}

fn third_party_origin() -> RuntimeOrigin {
	RuntimeOrigin::signed(Sr25519Keyring::Bob.to_account_id())
}

/// Encodes `unsubscribe` as `MembersSubscriber` does, with no parachain specified.
fn subscriber_unsubscribe_call() -> Vec<u8> {
	(NOTIFIER_PALLET_INDEX, 1u8, Option::<u32>::None).encode()
}

/// Encodes `request_replay` as `MembersSubscriber` does, for its own parachain.
fn subscriber_request_replay_call(identifier: Identifier, indices: Vec<RingIndex>) -> Vec<u8> {
	(NOTIFIER_PALLET_INDEX, 2u8, NEXT_ASSET_HUB_ID, identifier, indices).encode()
}

/// Builds the message that `MembersSubscriber` sends for `call`.
fn subscriber_message(call: Vec<u8>, origin_kind: OriginKind) -> Xcm<RuntimeCall> {
	Xcm(vec![
		UnpaidExecution { weight_limit: Unlimited, check_origin: None },
		Transact { origin_kind, call: call.into(), fallback_max_weight: None },
	])
}

/// Executes the message that `MembersSubscriber` sends for `call`, as asset hub.
///
/// The outcome is `Complete` also when the call fails, so a test must check the state.
fn execute_from_asset_hub(call: Vec<u8>, origin_kind: OriginKind) -> Outcome {
	XcmExecutor::<XcmConfig>::prepare_and_execute(
		sibling_location(NEXT_ASSET_HUB_ID),
		subscriber_message(call, origin_kind),
		&mut [0; 32],
		Weight::MAX,
		Weight::zero(),
	)
}

/// Stores a ring root at `ring_index`, which makes the index valid for a replay request.
fn insert_ring_root(identifier: Identifier, ring_index: RingIndex) {
	let intermediate = Crypto::start_members(RingDomainSize::Domain11);
	let root = Crypto::finish_members(intermediate.clone());
	indiv_pallet_members::Root::<Runtime>::insert(
		identifier,
		ring_index,
		indiv_pallet_members::RingRoot::<Runtime> { root, revision: 0, intermediate },
	);
}

/// Opens an HRMP channel to asset hub, so that `MembersNotifier` can send it a replay.
fn open_channel_to_asset_hub() {
	let channel = AbridgedHrmpChannel {
		max_capacity: 1000,
		max_total_size: 1_000_000,
		max_message_size: 100_000,
		msg_count: 0,
		total_size: 0,
		mqc_head: None,
	};
	RelevantMessagingState::<Runtime>::put(MessagingStateSnapshot {
		dmq_mqc_head: Default::default(),
		relay_dispatch_queue_remaining_capacity: Default::default(),
		ingress_channels: Vec::new(),
		egress_channels: vec![(asset_hub(), channel)],
	});
	assert_ok!(PolkadotXcm::force_default_xcm_version(
		RuntimeOrigin::root(),
		Some(xcm::latest::VERSION)
	));
}

/// Returns the number of replays that `MembersNotifier` sent.
fn replay_count() -> usize {
	System::events()
		.iter()
		.filter(|record| {
			matches!(
				record.event,
				RuntimeEvent::MembersNotifier(NotifierEvent::ReplayRequested { .. })
			)
		})
		.count()
}

#[test]
fn subscriber_origin_accepts_only_sibling_origins() {
	let resolve = |origin: RuntimeOrigin| EnsureSiblingParachain::try_origin(origin).ok();

	assert_eq!(
		resolve(cumulus_pallet_xcm::Origin::SiblingParachain(asset_hub()).into()),
		Some(asset_hub())
	);
	assert_eq!(
		resolve(RuntimeOrigin::signed(sovereign_account(NEXT_ASSET_HUB_ID))),
		Some(asset_hub())
	);
	assert_eq!(
		resolve(RuntimeOrigin::signed(sovereign_account(OTHER_SIBLING_ID))),
		Some(ParaId::from(OTHER_SIBLING_ID))
	);

	// A sovereign account ends in zeroes after the parachain ID.
	let mut near_miss: [u8; 32] = sovereign_account(NEXT_ASSET_HUB_ID).into();
	near_miss[31] = 1;

	assert_eq!(resolve(third_party_origin()), None);
	assert_eq!(resolve(RuntimeOrigin::signed(near_miss.into())), None);
	assert_eq!(resolve(RuntimeOrigin::root()), None);
	assert_eq!(resolve(cumulus_pallet_xcm::Origin::Relay.into()), None);
}

#[test]
fn subscriber_unsubscribe_message_removes_asset_hub() {
	for origin_kind in [OriginKind::SovereignAccount, OriginKind::Native] {
		new_test_ext().execute_with(|| {
			assert_ok!(MembersNotifier::subscribe_whitelisted(authorized_origin(), asset_hub()));

			let outcome = execute_from_asset_hub(subscriber_unsubscribe_call(), origin_kind);

			assert!(matches!(outcome, Outcome::Complete { .. }), "{origin_kind:?}: {outcome:?}");
			assert!(!Subscribers::<Runtime>::contains_key(asset_hub()), "{origin_kind:?}");
		});
	}
}

#[test]
fn third_party_and_other_sibling_cannot_unsubscribe_asset_hub() {
	new_test_ext().execute_with(|| {
		assert_ok!(MembersNotifier::subscribe_whitelisted(authorized_origin(), asset_hub()));

		assert_noop!(
			MembersNotifier::unsubscribe(third_party_origin(), Some(asset_hub())),
			DispatchError::BadOrigin
		);
		// A sibling unsubscribes only itself, whatever parachain the call specifies.
		assert_noop!(
			MembersNotifier::unsubscribe(
				RuntimeOrigin::signed(sovereign_account(OTHER_SIBLING_ID)),
				Some(asset_hub())
			),
			NotifierError::<Runtime>::SubscriberNotFound
		);
	});
}

#[test]
fn subscriber_replay_message_is_served_during_third_party_cooldown() {
	new_test_ext().execute_with(|| {
		let identifier = *PEOPLE_IDENTIFIER;
		let cooldown: u64 =
			<Runtime as indiv_pallet_members_notifier::Config>::ReplayCooldownSeconds::get();
		assert_ok!(MembersNotifier::subscribe_whitelisted(authorized_origin(), asset_hub()));
		insert_ring_root(identifier, 0);
		open_channel_to_asset_hub();

		// A third party starts the cooldown before the subscriber's request arrives.
		let now = 10_000;
		set_time(now);
		assert_ok!(MembersNotifier::request_replay(
			third_party_origin(),
			asset_hub(),
			identifier,
			vec![0].try_into().expect("one index is within the bound")
		));

		set_time(now + cooldown / 2);
		let call = subscriber_request_replay_call(identifier, vec![0]);
		let declared_weight = Weigher::weight(
			&mut subscriber_message(call.clone(), OriginKind::SovereignAccount),
			Weight::MAX,
		)
		.expect("the message has a weight");
		let outcome = execute_from_asset_hub(call, OriginKind::SovereignAccount);

		// The message does not use the weight of the remote surcharge.
		let surcharge = crate::people::MembersReplayRemoteWeight::get();
		assert_eq!(outcome, Outcome::Complete { used: declared_weight - surcharge });
		assert_eq!(replay_count(), 2);
		// The subscriber's request leaves the third party's cooldown unchanged.
		assert_eq!(LastReplayTime::<Runtime>::get(asset_hub(), identifier), Some(now));
	});
}
