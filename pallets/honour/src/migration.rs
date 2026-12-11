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
//! [`v2::CountActivePoints`] counts the votes that the points hold and removes the scores that
//! version 1 stores. Both are multi-block migrations and run in that order.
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
	use crate::{
		types::{CountChange, Honour},
		Counts,
	};

	#[cfg(feature = "try-runtime")]
	use crate::{inspect::Score, types::SUBJECT_DEFAULT_SCORE};

	/// The storage as version 1 sees it.
	pub mod v1 {
		use super::*;

		/// The honour score of each subject. A missing entry means a score of -1.
		#[storage_alias]
		pub type Tally<T: Config> = StorageMap<Pallet<T>, Blake2_128Concat, SubjectId, Honour>;
	}

	/// Counts every [`PointInfo::Active`] point into [`Counts`] and removes every entry of
	/// [`v1::Tally`] over several blocks.
	///
	/// The migration runs only at storage version 1 and sets the version to 2 when it completes. It
	/// must run after [`v1::MigratePointsToActive`]: at version 0 it logs an error and does
	/// nothing.
	///
	/// [`v1::MigratePointsToActive`]: super::v1::MigratePointsToActive
	pub struct CountActivePoints<T>(PhantomData<T>);

	/// The progress of [`CountActivePoints`].
	#[derive(Clone, Copy, Debug, Decode, Encode, Eq, MaxEncodedLen, PartialEq)]
	pub enum Progress {
		/// The migration counted the points up to and including the point with this alias.
		Counted(PointAlias),
		/// The migration counted every point and removes the tallies that remain. It resumes after
		/// the subject of the last removed tally.
		RemovingTallies(Option<SubjectId>),
	}

	impl<T: Config> SteppedMigration for CountActivePoints<T> {
		type Cursor = Progress;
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
			// An iteration that removes a remaining tally reads and writes less than an iteration
			// that counts a point, so the weight of one point covers both.
			let required = T::WeightInfo::migrate_v2_step();
			if meter.remaining().any_lt(required) {
				return Err(SteppedMigrationError::InsufficientWeight { required });
			}
			while meter.try_consume(required).is_ok() {
				// The iteration excludes the cursor, so a step never counts a point twice.
				let next_point = match cursor {
					Some(Progress::Counted(last)) =>
						Points::<T>::iter_from(Points::<T>::hashed_key_for(last)).next(),
					Some(Progress::RemovingTallies(_)) => None,
					None => Points::<T>::iter().next(),
				};
				if let Some((point_alias, point)) = next_point {
					if let PointInfo::Active { subject, direction, .. } = point {
						// The step removes the tally of a subject that has no counts yet.
						if !Counts::<T>::contains_key(subject) {
							v1::Tally::<T>::remove(subject);
						}
						// The step logs the error and continues. A failed migration freezes the
						// chain.
						if let Err(error) =
							Pallet::<T>::count(&subject, direction, CountChange::Add)
						{
							log::error!(
								target: LOG_TARGET,
								"cannot count the point {point_alias:?}: {error:?}",
							);
						}
					}
					cursor = Some(Progress::Counted(point_alias));
					continue;
				}
				// A tally that remains disagrees with the points or with the counts. The iteration
				// starts after the last removed tally, so a step never reads a removed entry again.
				let mut subjects = match cursor {
					Some(Progress::RemovingTallies(Some(last))) =>
						v1::Tally::<T>::iter_keys_from(v1::Tally::<T>::hashed_key_for(last)),
					_ => v1::Tally::<T>::iter_keys(),
				};
				let Some(subject) = subjects.next() else {
					log::info!(target: LOG_TARGET, "counted every point and removed every tally");
					StorageVersion::new(2).put::<Pallet<T>>();
					return Ok(None);
				};
				log::error!(
					target: LOG_TARGET,
					"the tally of subject {subject:?} remains after the count of every point",
				);
				v1::Tally::<T>::remove(subject);
				cursor = Some(Progress::RemovingTallies(Some(subject)));
			}
			Ok(cursor)
		}

		#[cfg(feature = "try-runtime")]
		fn pre_upgrade() -> Result<alloc::vec::Vec<u8>, sp_runtime::TryRuntimeError> {
			let version = Pallet::<T>::on_chain_storage_version();
			ensure!(version != 0, "`MigratePointsToActive` must run first");
			if version != 1 {
				return Ok(None::<PreUpgradeState>.encode());
			}
			Ok(Some(v1::Tally::<T>::iter().collect::<PreUpgradeState>()).encode())
		}

		#[cfg(feature = "try-runtime")]
		fn post_upgrade(state: alloc::vec::Vec<u8>) -> Result<(), sp_runtime::TryRuntimeError> {
			let state = Option::<PreUpgradeState>::decode_all(&mut &state[..])
				.map_err(|_| "the pre-upgrade state must decode")?;
			let Some(tallies) = state else {
				log::info!(target: LOG_TARGET, "the storage version was not 1; nothing to check");
				return Ok(());
			};

			ensure!(
				Counts::<T>::iter().collect::<CountsBySubject>() == counts_from_points::<T>(),
				"the counts must match the active points"
			);
			ensure!(
				v1::Tally::<T>::iter_keys().next().is_none(),
				"the migration must remove every tally"
			);
			for (subject, tally) in &tallies {
				ensure!(
					*tally != SUBJECT_DEFAULT_SCORE,
					"a tally must differ from the default score"
				);
				ensure!(
					<Pallet<T> as Score>::read(subject) == *tally,
					"the score from the counts must match the tally"
				);
			}
			// Every subject with a tally has a score other than the default. The number of such
			// scores equals the number of tallies, so no subject without a tally has one.
			ensure!(
				Counts::<T>::iter_values()
					.filter(|counts| counts.score() != SUBJECT_DEFAULT_SCORE)
					.count() == tallies.len(),
				"a subject without a tally must have the default score"
			);
			ensure!(
				Pallet::<T>::on_chain_storage_version() == 2,
				"the storage version must be 2 after the migration"
			);
			Ok(())
		}
	}

	/// The tallies that [`CountActivePoints::pre_upgrade`] hands to
	/// [`CountActivePoints::post_upgrade`].
	#[cfg(feature = "try-runtime")]
	type PreUpgradeState = alloc::vec::Vec<(SubjectId, Honour)>;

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
