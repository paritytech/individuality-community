/**
 * Prepare the people collection for ring-root delivery:
 *
 *   1. Create the collection if it doesn't exist yet (the `development` genesis
 *      preset skips it). `People.create_people_collection` takes an `Authorized`
 *      origin, so this script submits it as a v5 general transaction.
 *   2. Optionally shrink its onboarding (cohort) size. This is only done when
 *      `ONBOARDING_SIZE` is set explicitly.
 *
 *   pnpm run onboarding
 *   ONBOARDING_SIZE=2 pnpm run onboarding
 *
 * A small cohort lets the offchain worker build a new ring root after only a
 * few new members join the onboarding queue.
 */
import { connectPeople, devSigner, waitForFinality } from "./lib/client";
import { submitter, sudoSubmitter } from "./lib/submit";
import { createGeneralTxCreator } from "./lib/general-tx-creator";
import { PEOPLE_IDENTIFIER } from "./lib/constants";

const ONBOARDING_SIZE =
  process.env.ONBOARDING_SIZE == null ? null : Number(process.env.ONBOARDING_SIZE);

async function main() {
  const { client, api } = connectPeople();
  const signer = devSigner();
  const sudo = sudoSubmitter(api, signer);
  // Submits permissionless `#[pallet::authorize]` calls as v5 general transactions.
  const authorized = submitter(createGeneralTxCreator());

  try {
    await waitForFinality(client);
    if (await api.query.People.PeopleCollectionCreated.getValue()) {
      console.log("People collection already exists.");
    } else {
      console.log("Creating the people collection (authorized tx) ...");
      await authorized(api.tx.People.create_people_collection(), "People.create_people_collection");
    }

    if (ONBOARDING_SIZE == null) {
      console.log("Leaving people onboarding size unchanged (set ONBOARDING_SIZE to override).");
    } else {
      const tx = api.tx.Members.set_onboarding_size({
        identifier: PEOPLE_IDENTIFIER,
        onboarding_size: ONBOARDING_SIZE,
      });
      console.log(`Setting people onboarding size to ${ONBOARDING_SIZE} ...`);
      await sudo(tx.decodedCall, "Members.set_onboarding_size");
    }
  } finally {
    client.destroy();
  }
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
