/**
 * Usage example — take part in a game (the open / signed end-user flow).
 *
 * Calls:
 *   - Game.sign_up_with_account({ identifier_key, airdrops })                       — join as an active player
 *   - Game.sign_up_with_account_lite_invite({ account, identifier_key, airdrops })  — join as a new or archived account
 *   - Game.report({ full_report })                                                  — report after playing
 *
 * `signUp` in `lib/sign-up.ts` checks `Game.Players` to choose between the two
 * sign-up calls.
 *
 *   pnpm run game_participation
 *
 * Sign-up runs for real when a game is in its registration phase. `report` can
 * only be built/encoded here: a valid report needs your shuffled group (runtime
 * data) and must be sent during the reporting phase.
 */
import { AccountId, Binary, Enum } from "polkadot-api";
import { connectPeople, devSigner, waitForFinality } from "./lib/client";
import { signUp } from "./lib/sign-up";
import { submitter, sudoSubmitter } from "./lib/submit";

// The player's communication public key ([u8; 65]). The pallet stores it as-is
// (no on-chain validation), so a placeholder is fine for the example.
const COMMS_KEY = "0x" + "2a".repeat(65);

async function main() {
  const { client, api } = connectPeople();
  const signer = devSigner(); // //Alice — here acting as an ordinary player
  const me = AccountId(42).dec(signer.publicKey);
  const submitSigned = submitter(signer);
  // //Alice is also the dev sudo key. Sudo dispatches the lite invite for a new or
  // archived account.
  const sudo = sudoSubmitter(api, signer);

  try {
    await waitForFinality(client);
    const game = await api.query.Game.Game.getValue();
    if (!game) {
      console.log("No game in progress — schedule one first with `pnpm run game_scheduling`.");
      return;
    }
    console.log(`Game #${game.index} is in "${game.state.type}".`);

    // --- sign up -----------------------------------------------------------
    const player = await api.query.Game.Players.getValue(Enum("Account", me));
    if (player?.registration.type === "Registered") {
      console.log("Already signed up for the current game, skipping.");
    } else if (game.state.type !== "Registration") {
      console.log(`Can't sign up: game is "${game.state.type}", not "Registration".`);
    } else {
      console.log("Signing up ...");
      const r = await signUp(api, submitSigned, sudo, me, COMMS_KEY);
      console.log(`Signed up in block ${r.block.hash}`);
    }

    // --- report ------------------------------------------------------------
    // full_report is Vec<Vec<Report>>: one inner array per round, one entry per
    // co-player in your group, each Person or NotPerson. The shape below is
    // illustrative — a real report mirrors your actual shuffled group.
    const fullReport = [
      [Enum("Person"), Enum("NotPerson")], // round 1
      [Enum("Person"), Enum("Person")], // round 2
    ];
    const reportTx = api.tx.Game.report({ full_report: fullReport });
    console.log("report call (encoded):", Binary.toHex(await reportTx.getEncodedData()));
    console.log(
      "Submit `report` during the reporting phase, with one entry per co-player per round.",
    );
  } finally {
    client.destroy();
  }
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
