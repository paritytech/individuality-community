/**
 * Shared helpers for submitting transactions and reporting their outcome.
 *
 * Both build a `(tx or call, label)` submitter bound to a TxCreator. The submitter
 * throws a labeled error when the transaction fails.
 */
import type { TxCreator } from "polkadot-api";

// JSON.stringify throws on bigints, which chain values can carry.
const toJson = (v: unknown) => JSON.stringify(v, (_, x) => (typeof x === "bigint" ? x.toString() : x));

interface SubmitResult {
  ok: boolean;
  events: any;
  block: { hash: string };
  dispatchError?: unknown;
}

// A built transaction from any pallet: anything with a `createAndSubmit`.
interface BuiltTx {
  createAndSubmit: (txCreator: TxCreator<any>) => Promise<SubmitResult>;
}

// The minimal slice of a generated TypedApi we need to dispatch a Sudo.sudo
// call and read its inner result back off Sudo.Sudid. Both the People and Asset
// Hub APIs structurally satisfy this, so the helper stays chain-agnostic while
// the generic below keeps the `call` argument precisely typed per chain.
interface SudoApi {
  tx: {
    Sudo: {
      sudo: (arg: { call: any }) => {
        createAndSubmit: (txCreator: TxCreator<any>) => Promise<SubmitResult>;
      };
    };
  };
  event: {
    Sudo: {
      Sudid: {
        filter: (events: any) => Array<{ payload: { sudo_result: { success: boolean; value: unknown } } }>;
      };
    };
  };
}

/**
 * Build a `submit(tx, label)` for transactions that `txCreator` creates.
 * Throws on dispatch failure; logs `  <label>: ok` and returns the tx result.
 */
export function submitter(txCreator: TxCreator<any>) {
  return async <T extends BuiltTx>(tx: T, label: string): Promise<Awaited<ReturnType<T["createAndSubmit"]>>> => {
    const r = (await tx.createAndSubmit(txCreator)) as Awaited<ReturnType<T["createAndSubmit"]>>;
    if (!r.ok) throw new Error(`${label} failed: ${toJson(r.dispatchError)}`);
    console.log(`  ${label}: ok`);
    return r;
  };
}

/**
 * Build a `sudo(call, label)` submitter bound to `api`/`txCreator`. It submits the
 * call via `Sudo.sudo`, throws when the outer transaction or the inner call fails,
 * logs `  <label>: ok` on success, and returns the tx result.
 */
export function sudoSubmitter<A extends SudoApi>(api: A, txCreator: TxCreator<any>) {
  type Call = Parameters<A["tx"]["Sudo"]["sudo"]>[0]["call"];
  return async (call: Call, label: string) => {
    const r = await api.tx.Sudo.sudo({ call }).createAndSubmit(txCreator);
    if (!r.ok) throw new Error(`${label}: outer sudo tx failed: ${toJson(r.dispatchError)}`);
    const [sudid] = api.event.Sudo.Sudid.filter(r.events);
    if (sudid && !sudid.payload.sudo_result.success) {
      throw new Error(`${label}: inner call failed: ${toJson(sudid.payload.sudo_result.value)}`);
    }
    console.log(`  ${label}: ok`);
    return r;
  };
}
