# Examples

Runnable TypeScript examples for performing calls against the People chain and, where needed, the Asset Hub, using
[pnpm](https://pnpm.io), [tsx](https://tsx.is) and [PAPI](https://papi.how) (polkadot-api).

Each example is a small script that performs one task end to end. The calls are
typed from the chain's own metadata.

> [!NOTE]
> As of the moment of writing _(18th December 2026)_ the [polkadot.js apps UI](https://polkadot.js.org/apps/) can submit ordinary signed transactions, but it cannot build v5 general transactions. It therefore cannot submit `#[pallet::authorize]` calls (e.g. `People.create_people_collection`) or use the custom origin extensions in pipeline v1 (`AsPerson`, `VerifyMultiSignature`, …). Use PAPI for these. [`lib/general-tx-creator.ts`](lib/general-tx-creator.ts) builds a v5 general transaction on pipeline v0.

| Script | Side | What it does |
|---|---|---|
| `game_scheduling.ts` | operations | Schedule a game (`Game.schedule_games`). |
| `airdrop.ts` | operations | Enable an asset and schedule an airdrop event (`Airdrop.enable_asset` / `schedule_event`). |
| `subscriptions.ts` | operations | Subscribe Asset Hub to ring-root updates for the people and people-lite collections (`MembersNotifier.subscribe`). Needs the dual-chain network. |
| `dotns.ts` | operations | Set the dotNS dispatcher and grant attestation allowance (`DotnsGateway.*`). Runs against the Asset Hub. |
| `coinage.ts` | usage | Build coin calls — split / transfer / load / unload (`Coinage.*`, encode-only). |
| `game_participation.ts` | usage | Sign up for a game and build a report (`Game.sign_up_with_account` / `sign_up_with_account_lite_invite` / `report`). |
| `nft_minting.ts` | usage | Play a game for NFT claim credits, follow them to the Asset Hub and claim them (`Game.*`, `NftClaims.claim`). Needs the dual-chain network. |
| `nft_status.ts` | usage | Print the stage of every NFT claim credit of a claimant as it changes (`NftCreditsApi` / `NftClaimsApi`). Needs the dual-chain network. |

## Setup

1. **Install pnpm** — see <https://pnpm.io/installation>.

2. **Install dependencies** — installs the packages and generates the typed descriptors
   from the committed chain metadata (offline, no node needed):
   ```bash
   cd docs/examples
   pnpm run setup
   ```

The `.papi/` config, `metadata/*.scale` and the `package.json` of the generated
`@polkadot-api/descriptors` package are committed, so `pnpm install` finds the
package and `pnpm run setup` reproduces the types offline. The rest of that
package, which `pnpm run setup` generates, is git-ignored.

The `generated/` directory is for local generated artifacts: keep the relay
bundle under `generated/relaychain-bin/`, and expect `pnpm run spec:people` to
write `generated/people-chain-spec.json`.

### Chain metadata

Refresh the committed metadata in the same PR when an example starts to use a
runtime item that is new or changed. A runtime change that no example uses does
not need a refresh.

Fetch the metadata from running chains, for example the local
[People + Asset Hub](#people--asset-hub-dual-chain) network:
```bash
PEOPLE_RPC=ws://127.0.0.1:10010 pnpm run papi:add
ASSET_HUB_RPC=ws://127.0.0.1:10020 pnpm run papi:add:assethub
pnpm run typecheck
```

`papi add` also writes `wsUrl`, `genesis` and `codeHash` into
`.papi/polkadot-api.json`. Remove them before you commit, so that each entry
keeps only `metadata` and the config does not refer to a local endpoint.

`papi add <key> --wasm <runtime.compact.compressed.wasm>` reads the metadata
from a built runtime instead of a running chain, and writes only `metadata`.

A refresh also changes `.papi/descriptors/package.json`, so commit it with the
metadata.

## Running an example

Install the local relay-chain binary bundle once. `zombienet setup polkadot`
downloads `polkadot`, `polkadot-execute-worker`, and
`polkadot-prepare-worker` together into the current directory:

```bash
mkdir -p generated/relaychain-bin
cd generated/relaychain-bin
zombienet setup polkadot -y
cd ../..
```

On macOS, if the build cannot find `libclang`, set `LIBCLANG_PATH` to your LLVM
library directory before running the install command.

Check the installed bundle before starting the network:

```bash
export PATH="$(pwd)/generated/relaychain-bin:$PATH"
which -a polkadot polkadot-execute-worker polkadot-prepare-worker
polkadot --version
```

If `polkadot` resolves to an older binary before the newly installed bundle,
or the three commands resolve from different directories, move the new bundle
earlier in `PATH`; otherwise the relay validators can start and then
immediately exit with `Worker binaries could not be found`. A common symptom is
repeated Zombienet metrics errors while the People collator stays at block 0.

Start the local People chain in one terminal:

```bash
pnpm run node:people
```

This builds `next-people-paseo-runtime`, creates a local chain spec, and starts
the local network from `people-network.toml`. The People collator command is
`polkadot-omni-node`; the relay validators use the `polkadot` bundle above.
The People RPC is `ws://127.0.0.1:10010`.

Wait until the People chain starts producing blocks before running live
examples. It may sit at block 0 until the relay reaches the next session.

Then run examples from another terminal:

```bash
# Typecheck the examples without connecting to a node.
pnpm run typecheck

# Run a People example.
pnpm run game_scheduling

# Override the People endpoint.
PEOPLE_RPC=wss://<people-rpc> pnpm run game_scheduling

# Run the Asset Hub example against a separately running Asset Hub endpoint.
ASSET_HUB_RPC=wss://<asset-hub-rpc> pnpm run dotns
```

The examples are live scripts: they connect to the configured RPC endpoints,
read chain state, and submit the configured extrinsics. The local People network
uses these ports by default:

| Node | RPC |
|---|---|
| People collator | `ws://127.0.0.1:10010` |
| relay validator Alice | `ws://127.0.0.1:10000` |
| relay validator Bob | `ws://127.0.0.1:9955` |
| relay validator Charlie | `ws://127.0.0.1:9956` |
| relay validator Dave | `ws://127.0.0.1:9957` |

The local relay chain uses `rococo-local` because the current `polkadot` binary
exposes that local relay chain alias; the People runtime and package remain the
Paseo People runtime. `pnpm run spec:people` writes the generated People chain
spec to `generated/people-chain-spec.json`, which is ignored by git.

`coinage.ts` is encode-only for the extrinsics by design: Coinage
split/transfer require a custom coin origin, and load/unload require real ring
membership proof material. It still connects to the People chain to read
`Coinage.Instances`.

`game_participation.ts` only signs up if there is an active game in
`Registration`; it always keeps `report` encode-only because a real report must
match the player's shuffled group and reporting phase. An active player signs up
with `sign_up_with_account`. A new or archived account needs a lite person to
invite it with `sign_up_with_account_lite_invite`. On a local network, sudo
dispatches that invite as a lite alias (see `lib/sign-up.ts`).

## People + Asset Hub (dual-chain)

`people-network.toml` / `pnpm run node:people` above spawns the **People chain only** — the
lightest path, enough for the People examples. The AH-aware examples (`subscriptions`, `dotns`,
`nft_minting`, `nft_status`) need the **Asset Hub** too, which `assethub-network.toml` /
`pnpm run node:assethub` adds.

> **Heavier prerequisites.** The Asset Hub runtime (`next-asset-hub-paseo`) pulls in
> `pallet-revive`, which needs `solc` + `resolc` at build time (see [`docs/launch.md`](../launch.md)),
> and the node binaries must match the polkadot-sdk release this repo pins
> (`POLKADOT_RELEASE_VERSION`+`POLKADOT_RELEASE_PATCH` in [`.github/env`](../../.github/env),
> currently **`polkadot-stable2611`**). The generic `zombienet setup polkadot` bundle is a *latest*
> build and can fail the People PVF with a missing host import; install the `polkadot` relay
> bundle **and** `polkadot-omni-node` from the pinned tag instead:
> ```bash
> TAG=polkadot-stable2611
> cargo install polkadot           --git https://github.com/paritytech/polkadot-sdk --tag "$TAG" --locked
> cargo install polkadot-omni-node --git https://github.com/paritytech/polkadot-sdk --tag "$TAG" --locked
> which -a polkadot polkadot-execute-worker polkadot-prepare-worker polkadot-omni-node
> ```

Spawn the dual-chain network in one terminal (builds both runtimes, generates both chain specs,
then spawns relay + People + AH; leave it running):

```bash
pnpm run node:assethub
```

Default ports: relay alice `:10000`, People `:10010`, Asset Hub `:10020`.

Then, from another terminal, bring up the cross-chain link and subscribe AH to ring-root
updates. The HRMP channels are opened **at run time** (not at genesis; see
[`open-hrmp.ts`](open-hrmp.ts) for why):

```bash
pnpm run hrmp                          # force-open People<->AH HRMP channels, wait until both sides see them
pnpm run chunks                        # upload R2e9 and R2e10 ring-verifier chunk pages (enables ring building)
pnpm run subscribe                     # AH subscribes to ring-root updates for the people and people-lite collections
ONBOARDING_SIZE=1 pnpm run onboarding  # create the people collection if missing and set its onboarding size to 1
# or all four in order:
pnpm run bootstrap:assethub
```

| Script | What it does |
|---|---|
| `hrmp` | Force-open the People↔Asset Hub HRMP channels on the relay and block until both parachains see them (`Hrmp.force_open_hrmp_channel`). |
| `chunks` | Upload the R2e9 and R2e10 ring-verifier chunk pages to `ChunksManager.add_chunks` so the chain can build ring roots. Reads the chunk pages from `scripts/initial-setup/07-add-zk-chunks.sh`. |
| `subscribe` | Subscribe Asset Hub (para 1500) to ring-root updates for the people and people-lite collections (`MembersNotifier.subscribe`). |
| `onboarding` | Create the people collection if missing; only changes onboarding size when `ONBOARDING_SIZE` is set explicitly. |
| `bootstrap:assethub` | Convenience wrapper for the dual-chain path: `hrmp → chunks → subscribe → ONBOARDING_SIZE=1 onboarding`. |

`open-hrmp.ts` talks to the relay with PAPI's unsafe API, so the relay is **not** part of the
committed metadata and `pnpm run setup` stays offline. To refresh the People and Asset Hub
metadata from this network, see [Chain metadata](#chain-metadata).

## Notes

- **Signing.** The examples sign with the well-known dev key `//Alice` (see
  `lib/client.ts`). Replace it with the real manager-origin / sudo key for
  operations calls. Never commit a real mnemonic.
- **State reads.** The checks that decide whether an example submits anything
  read the best block, so they see a change before it is finalized.
- **pnpm + tsx is the documented path**, but Bun runs the scripts too.
