/**
 * Operations example — subscribe Asset Hub to ring-root updates for
 * the people and people-lite collections.
 *
 * Call: MembersNotifier.subscribe(...), wrapped in Sudo.sudo because it
 * requires a manager origin (backed by sudo on this chain).
 *
 *   pnpm run subscribe
 *
 * After this call the chain does the rest on its own: an offchain
 * worker sends paged initial ring roots to the subscriber over XCM,
 * then keeps sending updates as rings change.
 */
import { connectPeople, devSigner, waitForFinality } from "./lib/client";
import { sudoSubmitter } from "./lib/submit";
import {
  ASSET_HUB_PARA_ID,
  PEOPLE_IDENTIFIER,
  PEOPLE_LITE_IDENTIFIER,
  PEOPLE_LITE_RING_EXPONENT,
  PEOPLE_RING_EXPONENT,
  SUBSCRIBER_PALLET_INDEX,
} from "./lib/constants";

async function main() {
  const { client, api } = connectPeople();
  const signer = devSigner(); // //Alice — the dev sudo key on a local chain
  const sudo = sudoSubmitter(api, signer);

  try {
    await waitForFinality(client);
    // Parachain already subscribed — nothing to do.
    const existing = await api.query.MembersNotifier.Subscribers.getValue(ASSET_HUB_PARA_ID);
    if (existing) {
      console.log(`Para ${ASSET_HUB_PARA_ID} is already subscribed.`);
      return;
    }

    // Governance subscribes the parachain.
    const subscribeTx = api.tx.MembersNotifier.subscribe({
      subscriber_parachain_id: ASSET_HUB_PARA_ID,
      members_collections: [
        [PEOPLE_IDENTIFIER, PEOPLE_RING_EXPONENT],
        [PEOPLE_LITE_IDENTIFIER, PEOPLE_LITE_RING_EXPONENT],
      ],
      pallet_index: SUBSCRIBER_PALLET_INDEX,
    });
    console.log(
      `Subscribing para ${ASSET_HUB_PARA_ID} to ring-root updates for the people and people-lite collections ...`,
    );
    const result = await sudo(subscribeTx.decodedCall, "MembersNotifier.subscribe");
    console.log(`Subscribed in block ${result.block.hash}`);

    // The initial state transfer is now pending — the offchain worker delivers
    // it page by page.
    const pending = await api.query.MembersNotifier.PendingInit.getValue(ASSET_HUB_PARA_ID);
    if (pending) {
      console.log("Initial ring roots queued for delivery to the subscriber.");
    }
  } finally {
    client.destroy();
  }
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
