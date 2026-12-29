/** Shared constants for the examples. */
import { Binary, Enum } from "polkadot-api";

/**
 * The full-people collection identifier: `PEOPLE_IDENTIFIER` in the runtime
 * (`support/src/traits/reality.rs`), a 32-byte value — the text
 * `pop:polkadot.network/people` (27 chars) right-padded with 5 spaces to 32.
 */
export const PEOPLE_IDENTIFIER = Binary.toHex(Binary.fromText("pop:polkadot.network/people     "));

/** Ring exponent for the people collection (`MembersFlexibleRingExponent = R2e9`). */
export const PEOPLE_RING_EXPONENT = Enum("R2e9");

/** The people-lite collection identifier: `PEOPLE_LITE_IDENTIFIER` in the runtime, 32 bytes. */
export const PEOPLE_LITE_IDENTIFIER = Binary.toHex(Binary.fromText("pop:polkadot.network/people-lite"));

/** Ring exponent for the people-lite collection (`LitePeopleRingExponent = R2e9`). */
export const PEOPLE_LITE_RING_EXPONENT = Enum("R2e9");

/** The People chain's para id in this local network (`PEOPLE_ID` / `NEXT_PEOPLE_ID`). */
export const PEOPLE_PARA_ID = 1502;

/** The Asset Hub's para id in this local network (`ASSET_HUB_ID` / `NEXT_ASSET_HUB_ID`). */
export const ASSET_HUB_PARA_ID = 1500;

/**
 * Index of `MembersSubscriber` in the Asset Hub runtime's `construct_runtime!`
 * (`MembersSubscriber: indiv_pallet_members_subscriber = 97`).
 */
export const SUBSCRIBER_PALLET_INDEX = 97;
