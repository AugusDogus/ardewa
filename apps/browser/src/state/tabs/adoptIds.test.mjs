import assert from "node:assert/strict";
import { test } from "node:test";
import { adoptKind, cloneId, pendingRestore, restoreId } from "./adoptIds.ts";

test("an adopt id is a kind and a key, and only a restore id names a pending restore", () => {
  assert.deepEqual(adoptKind(restoreId("t1")), { kind: "restore", key: "t1" });
  assert.deepEqual(adoptKind(cloneId("t:2")), { kind: "clone", key: "t:2" });
  assert.equal(adoptKind("nonsense:1"), null);
  assert.equal(adoptKind("plain"), null);
  assert.equal(pendingRestore({ page: { kind: "asleep", wake: restoreId("t1") } }), "t1");
  assert.equal(pendingRestore({ page: { kind: "asleep", wake: "tab:7" } }), undefined);
});
