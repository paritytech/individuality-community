/**
 * Upload the ring-verifier chunk pages to `ChunksManager` so the People chain
 * can build ring roots: R2e9 for the people and people-lite rings, R2e10 for
 * coinage's recycler and paid unload token rings.
 *
 *   pnpm run chunks
 *
 * Without this, `ChunksManager.Chunks` is empty (genesis stores only page
 * hashes), every `Members::build_ring` aborts with `CouldNotPush`, no ring root
 * is produced, and the Asset Hub members-subscriber stays empty.
 *
 * `add_chunks` takes an `Authorized` origin, so this script submits each page
 * as a v5 general transaction. Idempotent: pages already present on-chain are
 * skipped.
 *
 * Reads the chunk pages from `scripts/initial-setup/07-add-zk-chunks.sh`.
 */
import { readFileSync } from "node:fs";
import { Binary, Enum } from "polkadot-api";
import { connectPeople, waitForFinality } from "./lib/client";
import { submitter } from "./lib/submit";
import { createGeneralTxCreator } from "./lib/general-tx-creator";

const RING_EXPONENTS = ["R2e9", "R2e10"] as const;
const SETUP_SCRIPT = new URL("../../scripts/initial-setup/07-add-zk-chunks.sh", import.meta.url);

/** Reads the pages from the `<exponent>_PAGE<index>=0x…` lines of the setup script, in index order. */
function readPages(exponent: (typeof RING_EXPONENTS)[number]): Uint8Array[] {
  const script = readFileSync(SETUP_SCRIPT, "utf8");
  const lines = [...script.matchAll(new RegExp(`^${exponent}_PAGE(\\d+)=(0x[0-9a-f]+)$`, "gm"))];
  if (lines.length === 0) throw new Error(`No ${exponent} pages in ${SETUP_SCRIPT.pathname}`);
  return lines.map(([, index, hex], position) => {
    if (Number(index) !== position) throw new Error(`${exponent}_PAGE${index} is out of order`);
    return Binary.fromHex(hex);
  });
}

async function main() {
  const { client, api } = connectPeople();
  const authorized = submitter(createGeneralTxCreator());

  try {
    await waitForFinality(client);
    for (const exponent of RING_EXPONENTS) {
      const pages = readPages(exponent);
      console.log(`Uploading ${pages.length} ${exponent} chunk page(s) ...`);
      for (const [page, bytes] of pages.entries()) {
        const existing = await api.query.ChunksManager.Chunks.getValue(Enum(exponent), page);
        if (existing !== undefined) {
          console.log(`  ${exponent} page ${page}: already present, skipping.`);
          continue;
        }
        const tx = api.tx.ChunksManager.add_chunks({
          ring_exponent: Enum(exponent),
          page_index: page,
          encoded_chunks: bytes,
        });
        await authorized(tx, `add_chunks ${exponent} page ${page} (${bytes.length} bytes)`);
      }
    }
    console.log("All chunk pages present. Ring building can now proceed.");
  } finally {
    client.destroy();
  }
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
