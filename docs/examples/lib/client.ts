/**
 * Shared helpers for the examples.
 *
 * `people` and `assethub` come from the PAPI descriptors that `pnpm run setup`
 * generates from the committed metadata (see the README).
 */
import { createClient, type PolkadotClient } from "polkadot-api";
import { getWsProvider } from "polkadot-api/ws";
import { getTxCreator } from "polkadot-api/tx-creator";
import { assethub, people } from "@polkadot-api/descriptors";
import { sr25519CreateDerive } from "@polkadot-labs/hdkd";
import {
  DEV_PHRASE,
  entropyToMiniSecret,
  mnemonicToEntropy,
} from "@polkadot-labs/hdkd-helpers";

/** People chain RPC endpoint. Override with `PEOPLE_RPC=wss://… pnpm run …`. */
export const PEOPLE_RPC = process.env.PEOPLE_RPC ?? "ws://127.0.0.1:10010";

/** Asset Hub RPC endpoint. Override with `ASSET_HUB_RPC=wss://… pnpm run …`. */
export const ASSET_HUB_RPC = process.env.ASSET_HUB_RPC ?? "ws://127.0.0.1:10020";

/** Connect to the People chain and return the typed API plus the raw client. */
export function connectPeople() {
  const client = createClient(getWsProvider(PEOPLE_RPC));
  return { client, api: client.getTypedApi(people) };
}

/** Connect to the Asset Hub and return the typed API plus the raw client. */
export function connectAssetHub() {
  const client = createClient(getWsProvider(ASSET_HUB_RPC));
  return { client, api: client.getTypedApi(assethub) };
}

/** Relay chain RPC endpoint (alice validator). Override with `RELAY_RPC=…`. */
export const RELAY_RPC = process.env.RELAY_RPC ?? "ws://127.0.0.1:10000";

/**
 * Connect to the relay chain with PAPI's unsafe API.
 *
 * The relay is only used to open HRMP channels (`Hrmp` + `Sudo`, both stock
 * pallets), and it is deliberately not part of the committed PAPI descriptors —
 * adding it would require committing relay metadata and break the offline
 * `papi generate` in `pnpm run setup`. The unsafe API resolves calls by name at
 * run time, which is all `open-hrmp.ts` needs.
 */
export function connectRelay() {
  const client = createClient(getWsProvider(RELAY_RPC));
  return { client, api: client.getUnsafeApi() };
}

/**
 * A dev signer derived from the well-known dev phrase (`//Alice` by default).
 * In real operations this would be your manager-origin / sudo key instead.
 */
export function devSigner(uri = "//Alice") {
  const miniSecret = entropyToMiniSecret(mnemonicToEntropy(DEV_PHRASE));
  const keypair = sr25519CreateDerive(miniSecret)(uri);
  return getTxCreator(keypair.publicKey, "Sr25519", keypair.sign);
}

/**
 * Reads the chain's own time in seconds. Every game and airdrop timestamp is measured against it.
 *
 * The read is at the best block, not the finalized one. Finality lags authoring by about 12
 * seconds. A timestamp computed from a stale clock loses that lag from a schedule's margin.
 */
export async function chainNow(api: ReturnType<typeof connectPeople>["api"]): Promise<number> {
  return Number((await api.query.Timestamp.Now.getValue({ at: "best" })) / 1000n);
}

/** Waits until finality reaches the current best block. */
export async function waitForFinality(client: PolkadotClient): Promise<void> {
  const best = (await client.getBestBlocks())[0]?.number ?? 0;
  while ((await client.getFinalizedBlock()).number < best) {
    await new Promise((resolve) => setTimeout(resolve, 1000));
  }
}

/**
 * Whether the parachain of `api` lists an egress HRMP channel to `recipient` in its relevant
 * messaging state, which happens once the channel is open.
 */
export async function seesEgressTo(api: any, recipient: number): Promise<boolean> {
  const rms = await api.query.ParachainSystem.RelevantMessagingState.getValue();
  const channels: Array<[number, unknown]> = rms?.egress_channels ?? [];
  return channels.some(([id]) => id === recipient);
}
