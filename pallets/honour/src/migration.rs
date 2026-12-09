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

//! Storage migrations for the honour pallet.
//!
//! [`v1::MigratePointsToActive`] stores every point in the layout of version 1. Then
//! [`v2::CountActivePoints`] counts the votes that the points hold, and [`v3::RemoveTally`]
//! removes the scores that version 2 stores. All three are multi-block migrations and run in that
//! order.
//!
//! `try-runtime on-runtime-upgrade` reports a storage version mismatch and undecodable entries
//! for the upgrade that carries a multi-block migration. Both are expected: the pallet checks run
//! after the single-block migrations and before the multi-block migrations.

use crate::{
	types::{Direction, PointAlias, PointInfo, Seconds, SubjectAlias, SubjectId},
	weights::WeightInfo,
	Config, Pallet, Points,
};
use frame_support::{
	migrations::{MigrationId, SteppedMigration, SteppedMigrationError},
	pallet_prelude::*,
	storage_alias,
	weights::WeightMeter,
};

#[cfg(feature = "try-runtime")]
use codec::DecodeAll;

const LOG_TARGET: &str = "runtime::indiv-pallet-honour::migration";

pub mod v1 {
	use super::*;

	/// The storage as version 0 sees it.
	pub mod v0 {
		use super::*;

		/// A point that holds a vote. Version 0 has no cleared points.
		#[derive(Encode, Decode, Clone, PartialEq, Eq, Debug, TypeInfo, MaxEncodedLen)]
		pub struct PointInfo {
			pub subject: SubjectId,
			pub subject_alias: SubjectAlias,
			pub direction: Direction,
			pub last_used_at: Seconds,
		}

		impl From<PointInfo> for crate::types::PointInfo {
			fn from(point: PointInfo) -> Self {
				Self::Active {
					subject: point.subject,
					subject_alias: point.subject_alias,
					direction: point.direction,
					last_used_at: point.last_used_at,
				}
			}
		}

		#[storage_alias]
		pub type Points<T: Config> = StorageMap<Pallet<T>, Blake2_128Concat, PointAlias, PointInfo>;
	}

	/// Stores every point of version 0 as a [`PointInfo::Active`] point over several blocks.
	///
	/// The migration sets the storage version to 1 when it completes. It does nothing if the
	/// storage version is not 0.
	pub struct MigratePointsToActive<T>(PhantomData<T>);

	impl<T: Config> SteppedMigration for MigratePointsToActive<T> {
		type Cursor = PointAlias;
		type Identifier = MigrationId<19>;

		fn id() -> Self::Identifier {
			MigrationId { pallet_id: *b"indiv-pallet-honour", version_from: 0, version_to: 1 }
		}

		fn step(
			mut cursor: Option<Self::Cursor>,
			meter: &mut WeightMeter,
		) -> Result<Option<Self::Cursor>, SteppedMigrationError> {
			if Pallet::<T>::on_chain_storage_version() != 0 {
				return Ok(None);
			}
			let required = T::WeightInfo::migrate_v1_step();
			if meter.remaining().any_lt(required) {
				return Err(SteppedMigrationError::InsufficientWeight { required });
			}
			while meter.try_consume(required).is_ok() {
				// The map iterates in key order, so every point after the cursor still has the
				// layout of version 0.
				let mut points = match cursor {
					Some(last) => v0::Points::<T>::iter_from(v0::Points::<T>::hashed_key_for(last)),
					None => v0::Points::<T>::iter(),
				};
				let Some((point_alias, point)) = points.next() else {
					log::info!(target: LOG_TARGET, "stored all points as active points");
					StorageVersion::new(1).put::<Pallet<T>>();
					return Ok(None);
				};
				Points::<T>::insert(point_alias, PointInfo::from(point));
				cursor = Some(point_alias);
			}
			Ok(cursor)
		}

		#[cfg(feature = "try-runtime")]
		fn pre_upgrade() -> Result<alloc::vec::Vec<u8>, sp_runtime::TryRuntimeError> {
			if Pallet::<T>::on_chain_storage_version() != 0 {
				return Ok(None::<PreUpgradeState>.encode());
			}
			Ok(Some(v0::Points::<T>::iter().collect::<PreUpgradeState>()).encode())
		}

		#[cfg(feature = "try-runtime")]
		fn post_upgrade(state: alloc::vec::Vec<u8>) -> Result<(), sp_runtime::TryRuntimeError> {
			let state = Option::<PreUpgradeState>::decode_all(&mut &state[..])
				.map_err(|_| "the pre-upgrade state must decode")?;
			let Some(points) = state else {
				log::info!(target: LOG_TARGET, "the storage version was not 0; nothing to check");
				return Ok(());
			};

			ensure!(
				Points::<T>::iter_keys().count() == points.len(),
				"the migration must keep every point"
			);
			for (point_alias, point) in points {
				let Some(PointInfo::Active { subject, subject_alias, direction, last_used_at }) =
					Points::<T>::get(point_alias)
				else {
					return Err("a point must become an active point".into());
				};
				ensure!(
					subject == point.subject &&
						subject_alias == point.subject_alias &&
						direction == point.direction &&
						last_used_at == point.last_used_at,
					"an active point must keep the fields of the version 0 point"
				);
			}
			ensure!(
				Pallet::<T>::on_chain_storage_version() == 1,
				"the storage version must be 1 after the migration"
			);
			Ok(())
		}
	}

	/// The version 0 points that [`MigratePointsToActive::pre_upgrade`] hands to
	/// [`MigratePointsToActive::post_upgrade`].
	#[cfg(feature = "try-runtime")]
	type PreUpgradeState = alloc::vec::Vec<(PointAlias, v0::PointInfo)>;
}

pub mod v2 {
	use super::*;
	use crate::types::CountChange;

	/// Counts every [`PointInfo::Active`] point into [`Counts`](crate::Counts) over several blocks.
	///
	/// The migration runs only at storage version 1 and sets the version to 2 when it completes. It
	/// must run after [`v1::MigratePointsToActive`]: at version 0 it logs an error and does
	/// nothing.
	///
	/// [`v1::MigratePointsToActive`]: super::v1::MigratePointsToActive
	pub struct CountActivePoints<T>(PhantomData<T>);

	impl<T: Config> SteppedMigration for CountActivePoints<T> {
		type Cursor = PointAlias;
		type Identifier = MigrationId<19>;

		fn id() -> Self::Identifier {
			MigrationId { pallet_id: *b"indiv-pallet-honour", version_from: 1, version_to: 2 }
		}

		fn step(
			mut cursor: Option<Self::Cursor>,
			meter: &mut WeightMeter,
		) -> Result<Option<Self::Cursor>, SteppedMigrationError> {
			let version = Pallet::<T>::on_chain_storage_version();
			if version == 0 {
				log::error!(
					target: LOG_TARGET,
					"the storage version is 0; `MigratePointsToActive` must run first",
				);
				return Ok(None);
			}
			if version != 1 {
				return Ok(None);
			}
			let required = T::WeightInfo::migrate_v2_step();
			if meter.remaining().any_lt(required) {
				return Err(SteppedMigrationError::InsufficientWeight { required });
			}
			while meter.try_consume(required).is_ok() {
				// The iteration excludes the cursor, so a step never counts a point twice.
				let mut points = match cursor {
					Some(last) => Points::<T>::iter_from(Points::<T>::hashed_key_for(last)),
					None => Points::<T>::iter(),
				};
				let Some((point_alias, point)) = points.next() else {
					log::info!(target: LOG_TARGET, "counted all active points");
					StorageVersion::new(2).put::<Pallet<T>>();
					return Ok(None);
				};
				if let PointInfo::Active { subject, direction, .. } = point {
					// The step logs the error and continues. A failed migration freezes the chain.
					if let Err(error) = Pallet::<T>::count(&subject, direction, CountChange::Add) {
						log::error!(
							target: LOG_TARGET,
							"cannot count the point {point_alias:?}: {error:?}",
						);
					}
				}
				cursor = Some(point_alias);
			}
			Ok(cursor)
		}

		#[cfg(feature = "try-runtime")]
		fn pre_upgrade() -> Result<alloc::vec::Vec<u8>, sp_runtime::TryRuntimeError> {
			let version = Pallet::<T>::on_chain_storage_version();
			ensure!(version != 0, "`MigratePointsToActive` must run first");
			Ok((version == 1).encode())
		}

		#[cfg(feature = "try-runtime")]
		fn post_upgrade(state: alloc::vec::Vec<u8>) -> Result<(), sp_runtime::TryRuntimeError> {
			let from_version_1 = bool::decode_all(&mut &state[..])
				.map_err(|_| "the pre-upgrade state must decode")?;
			if !from_version_1 {
				log::info!(target: LOG_TARGET, "the storage version was not 1; nothing to check");
				return Ok(());
			}
			ensure!(
				crate::Counts::<T>::iter().collect::<CountsBySubject>() ==
					counts_from_points::<T>(),
				"the counts must match the active points"
			);
			ensure!(
				Pallet::<T>::on_chain_storage_version() == 2,
				"the storage version must be 2 after the migration"
			);
			Ok(())
		}
	}

	/// The counts of each subject, ordered by subject.
	#[cfg(any(test, feature = "try-runtime"))]
	pub(crate) type CountsBySubject =
		alloc::collections::BTreeMap<SubjectId, crate::types::VoteCounts>;

	/// The counts that the [`PointInfo::Active`] points imply, without subjects that hold no
	/// votes.
	#[cfg(any(test, feature = "try-runtime"))]
	pub(crate) fn counts_from_points<T: Config>() -> CountsBySubject {
		let mut counts = CountsBySubject::new();
		for point in Points::<T>::iter_values() {
			if let PointInfo::Active { subject, direction, .. } = point {
				*counts.entry(subject).or_default().of_mut(direction) += 1;
			}
		}
		counts
	}
}

pub mod v3 {
	use super::*;
	use crate::types::Honour;

	#[cfg(feature = "try-runtime")]
	use crate::{inspect::Score, types::SUBJECT_DEFAULT_SCORE};

	/// The storage as version 2 sees it.
	pub mod v2 {
		use super::*;

		/// The honour score of each subject. A missing entry means a score of -1.
		#[storage_alias]
		pub type Tally<T: Config> = StorageMap<Pallet<T>, Blake2_128Concat, SubjectId, Honour>;
	}

	/// Removes every entry of [`v2::Tally`] over several blocks.
	///
	/// [`Counts`](crate::Counts) holds the votes that the score derives from. The migration runs
	/// only at storage version 2 and sets the version to 3 when it completes. It must run after
	/// [`CountActivePoints`]: at version 0 or 1 it logs an error and does nothing.
	///
	/// [`CountActivePoints`]: super::v2::CountActivePoints
	pub struct RemoveTally<T>(PhantomData<T>);

	impl<T: Config> SteppedMigration for RemoveTally<T> {
		type Cursor = SubjectId;
		type Identifier = MigrationId<19>;

		fn id() -> Self::Identifier {
			MigrationId { pallet_id: *b"indiv-pallet-honour", version_from: 2, version_to: 3 }
		}

		fn step(
			mut cursor: Option<Self::Cursor>,
			meter: &mut WeightMeter,
		) -> Result<Option<Self::Cursor>, SteppedMigrationError> {
			let version = Pallet::<T>::on_chain_storage_version();
			if version < 2 {
				log::error!(
					target: LOG_TARGET,
					"the storage version is {version:?}; `CountActivePoints` must run first",
				);
				return Ok(None);
			}
			if version != 2 {
				return Ok(None);
			}
			let required = T::WeightInfo::migrate_v3_step();
			if meter.remaining().any_lt(required) {
				return Err(SteppedMigrationError::InsufficientWeight { required });
			}
			while meter.try_consume(required).is_ok() {
				// The iteration starts after the last removed subject, so a step never reads a
				// removed entry again.
				let mut subjects = match cursor {
					Some(last) =>
						v2::Tally::<T>::iter_keys_from(v2::Tally::<T>::hashed_key_for(last)),
					None => v2::Tally::<T>::iter_keys(),
				};
				let Some(subject) = subjects.next() else {
					log::info!(target: LOG_TARGET, "removed the tally of every subject");
					StorageVersion::new(3).put::<Pallet<T>>();
					return Ok(None);
				};
				v2::Tally::<T>::remove(subject);
				cursor = Some(subject);
			}
			Ok(cursor)
		}

		#[cfg(feature = "try-runtime")]
		fn pre_upgrade() -> Result<alloc::vec::Vec<u8>, sp_runtime::TryRuntimeError> {
			let version = Pallet::<T>::on_chain_storage_version();
			ensure!(version >= 2, "`CountActivePoints` must run first");
			if version != 2 {
				return Ok(None::<TalliesBySubject>.encode());
			}
			Ok(Some(v2::Tally::<T>::iter().collect::<TalliesBySubject>()).encode())
		}

		#[cfg(feature = "try-runtime")]
		fn post_upgrade(state: alloc::vec::Vec<u8>) -> Result<(), sp_runtime::TryRuntimeError> {
			let state = Option::<TalliesBySubject>::decode_all(&mut &state[..])
				.map_err(|_| "the pre-upgrade state must decode")?;
			let Some(tallies) = state else {
				log::info!(target: LOG_TARGET, "the storage version was not 2; nothing to check");
				return Ok(());
			};

			ensure!(
				v2::Tally::<T>::iter_keys().next().is_none(),
				"the migration must remove every tally"
			);
			let mismatches = find_score_mismatches::<T>(&tallies);
			for subject in &mismatches {
				log::error!(
					target: LOG_TARGET,
					"the score of subject {subject:?} from its counts differs from its tally",
				);
			}
			ensure!(mismatches.is_empty(), "the score from the counts must match the tally");
			ensure!(
				Pallet::<T>::on_chain_storage_version() == 3,
				"the storage version must be 3 after the migration"
			);
			Ok(())
		}
	}

	/// The tally of each subject, ordered by subject.
	#[cfg(feature = "try-runtime")]
	pub(crate) type TalliesBySubject = alloc::collections::BTreeMap<SubjectId, Honour>;

	/// Find the subjects whose score from [`Counts`](crate::Counts) differs from their tally.
	///
	/// A subject without a tally has the score [`SUBJECT_DEFAULT_SCORE`].
	#[cfg(feature = "try-runtime")]
	pub(crate) fn find_score_mismatches<T: Config>(
		tallies: &TalliesBySubject,
	) -> alloc::vec::Vec<SubjectId> {
		tallies
			.keys()
			.copied()
			.chain(crate::Counts::<T>::iter_keys())
			.collect::<alloc::collections::BTreeSet<_>>()
			.into_iter()
			.filter(|subject| {
				let tally = tallies.get(subject).copied().unwrap_or(SUBJECT_DEFAULT_SCORE);
				<Pallet<T> as Score>::read(subject) != tally
			})
			.collect()
	}
}
