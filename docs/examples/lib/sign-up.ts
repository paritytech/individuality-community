/**
 * Signs an account up for the game that is in its registration phase.
 *
 * An active player, one with an entry in `Game.Players`, signs up with
 * `Game.sign_up_with_account`. A new or archived account needs a lite invite
 * (`Game.sign_up_with_account_lite_invite`), sent from the lite alias of a lite
 * person in the score context. A real lite person proves that alias with a ring
 * proof. On a local network, sudo dispatches the invite with
 * `Utility.dispatch_as_fallible` instead, under a lite alias made of the
 * account's own bytes. A lite person invites one account, ever, so each
 * account needs its own lite alias.
 */
import { Blake2256 } from "@polkadot-api/substrate-bindings";
import { AccountId, Binary, Enum, type SS58String } from "polkadot-api";
import type { connectPeople } from "./client";
import type { submitter, sudoSubmitter } from "./submit";

type PeopleApi = ReturnType<typeof connectPeople>["api"];

/**
 * The context of the score pallet, as `indiv_pallet_score::Pallet::score_context`
 * builds it.
 *
 * The preimage is `"product/peopl." ++ network_suffix ++ "/"` and the expanded
 * suffix of index 0: the index as a little-endian `u32`, then the first 28 bytes
 * of `blake2_256("product-account-index")`.
 *
 * The network suffix is chain storage, so this reads it from the chain instead
 * of using the `Score.score_context` constant, which the metadata computes from
 * the state it came from.
 */
async function scoreContext(api: PeopleApi): Promise<string> {
  const networkSuffix = await api.query.NetworkSuffix.NetworkSuffix.getValue({ at: "best" });
  const suffix = new Uint8Array(32);
  suffix.set(Blake2256(Binary.fromText("product-account-index")).slice(0, 28), 4);
  const preimage = [
    ...Binary.fromText("product/peopl."),
    ...networkSuffix,
    ...Binary.fromText("/"),
    ...suffix,
  ];
  return Binary.toHex(Blake2256(Uint8Array.from(preimage)));
}

/**
 * Signs `account` up with `identifierKey` and returns the result of the sign-up
 * transaction. `submit` signs as `account`, `sudo` as the sudo key.
 */
export async function signUp(
  api: PeopleApi,
  submit: ReturnType<typeof submitter>,
  sudo: ReturnType<typeof sudoSubmitter<PeopleApi>>,
  account: SS58String,
  identifierKey: string,
): Promise<{ block: { hash: string } }> {
  const player = await api.query.Game.Players.getValue(Enum("Account", account), {
    at: "best",
  });
  if (player !== undefined) {
    return await submit(
      api.tx.Game.sign_up_with_account({ identifier_key: identifierKey, airdrops: undefined }),
      "Game.sign_up_with_account",
    );
  }
  // The game checks only the context of a lite alias, so `revision` and `ring`
  // are placeholders.
  const origin = Enum("LiteAlias", {
    revision: 0,
    ring: 0,
    ca: { alias: Binary.toHex(AccountId().enc(account)), context: await scoreContext(api) },
  });
  const liteInvite = api.tx.Game.sign_up_with_account_lite_invite({
    account,
    identifier_key: identifierKey,
    airdrops: undefined,
  });
  return await sudo(
    api.tx.Utility.dispatch_as_fallible({
      as_origin: Enum("PeopleLite", origin),
      call: liteInvite.decodedCall,
    }).decodedCall,
    "Game.sign_up_with_account_lite_invite",
  );
}
