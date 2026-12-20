// A TxCreator that creates v5 general transactions for permissionless
// `#[pallet::authorize]` calls such as `People.create_people_collection`,
// which take an `Authorized` origin. A general transaction does not have a
// signature, so its transaction extensions authorize it.
//
// PAPI calls the TxCreator with the call data and the transaction extensions
// that PAPI supplies, and broadcasts the bytes that the TxCreator returns.
// `withCommonExtensions` adds the common transaction extensions
// (`CheckGenesis`, `CheckMortality`, …) and every other extension that it can
// encode without a value. `withNonce` adds `CheckNonce`. `generalTxCreator`
// puts their explicit data in metadata order and builds the extrinsic with
// `createV5Tx` (RFC-0084 / RFC-0099).
import { createV5Tx, withCommonExtensions, withNonce } from "@polkadot-api/signers-common";
import { decAnyMetadata, unifyMetadata } from "@polkadot-api/substrate-bindings";
import { Binary, type TxCreator } from "polkadot-api";

// The transaction extension version to use when PAPI requests none.
const EXTENSION_VERSION = 0;

const generalTxCreator: TxCreator<[]> = async (payload) => {
  const decMeta = unifyMetadata(decAnyMetadata(payload.context.metadata));
  const version = payload.txExtVersion ?? EXTENSION_VERSION;
  const extra = decMeta.extrinsic.extensionsByVersion[version].map(({ identifier }) => {
    const ext = payload.extensions.find(({ id }) => id === identifier);
    if (!ext) throw new Error(`Missing ${identifier} transaction extension`);
    return Binary.fromHex(ext.extra);
  });
  return Binary.toHex(createV5Tx(version, extra, Binary.fromHex(payload.callData)));
};

// `withNonce` reads the nonce of the account it gets. A general transaction
// does not have an account, so it gets the zero account. `CheckNonce` checks
// the nonce only for a signed origin, so the value does not matter.
export function createGeneralTxCreator() {
  return withNonce(new Uint8Array(32))(withCommonExtensions(generalTxCreator));
}
