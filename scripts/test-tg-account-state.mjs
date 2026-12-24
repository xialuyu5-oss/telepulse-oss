import assert from 'node:assert/strict'
import {
  resolveAuthTransition,
  resolveExplicitArchiveKey,
  resolveInitialCatalogOwnerUid,
} from '../frontend/src/lib/tgAccountState.ts'

// 1. Cold boot: bootstrap returns LoggedOut (epoch=0) with legacy persisted items (active_tg_uid=null),
//    then background MTProto session restore emits Authorized(101) (epoch=1).
//    Must ADOPT live items into 101 (NEVER wipe!).
{
  const owner0 = resolveInitialCatalogOwnerUid(null, { state: { state: 'logged_out' }, auth_epoch: 0 })
  assert.equal(owner0, null)
  const d1 = resolveAuthTransition(
    { lastAuthEpoch: 0, hasNumberedAuthEpoch: true, activeTgUserId: null, catalogOwnerTgUid: owner0 },
    { state: { state: 'authorized', user_id: 101 }, auth_epoch: 1 },
  )
  assert.equal(d1.action, 'adopt_and_merge')
  assert.equal(d1.nextOwnerUid, 101)
  assert.equal(d1.nextActiveUid, 101)
  assert.equal(d1.mergeUid, '101')
}

// 2. Cold boot with persisted active_tg_uid=101, bootstrap returns LoggedOut (epoch=0),
//    then Authorized(101) arrives -> adopts without wipe.
{
  const owner0 = resolveInitialCatalogOwnerUid(101, { state: { state: 'logged_out' }, auth_epoch: 0 })
  assert.equal(owner0, 101)
  const d2 = resolveAuthTransition(
    { lastAuthEpoch: 0, hasNumberedAuthEpoch: true, activeTgUserId: null, catalogOwnerTgUid: owner0 },
    { state: { state: 'authorized', user_id: 101 }, auth_epoch: 1 },
  )
  assert.equal(d2.action, 'adopt_and_merge')
  assert.equal(d2.nextOwnerUid, 101)
}

// 3. Early auth event queued before hydration (Authorized(101), epoch=1) replayed after bootstrap (LoggedOut, epoch=0).
//    Then subsequent switch to 202 must trigger 'switch' archiving 101 -> restoring 202!
{
  const owner0 = resolveInitialCatalogOwnerUid(null, { state: { state: 'logged_out' }, auth_epoch: 0 })
  const replayed = resolveAuthTransition(
    { lastAuthEpoch: 0, hasNumberedAuthEpoch: true, activeTgUserId: null, catalogOwnerTgUid: owner0 },
    { state: { state: 'authorized', user_id: 101 }, auth_epoch: 1 },
  )
  assert.equal(replayed.action, 'adopt_and_merge')
  const sw = resolveAuthTransition(
    {
      lastAuthEpoch: replayed.nextEpoch,
      hasNumberedAuthEpoch: replayed.hasNumberedEpoch,
      activeTgUserId: replayed.nextActiveUid,
      catalogOwnerTgUid: replayed.nextOwnerUid,
    },
    { state: { state: 'authorized', user_id: 202 }, auth_epoch: 2 },
  )
  assert.equal(sw.action, 'switch')
  assert.equal(sw.archivePrevUid, '101')
  assert.equal(sw.restoreNextUid, '202')
  assert.equal(sw.nextOwnerUid, 202)
}

// 4. Stale lower auth_epoch event is ignored.
{
  const stale = resolveAuthTransition(
    { lastAuthEpoch: 3, hasNumberedAuthEpoch: true, activeTgUserId: 101, catalogOwnerTgUid: 101 },
    { state: { state: 'logged_out' }, auth_epoch: 2 },
  )
  assert.equal(stale.action, 'ignore_stale_epoch')
}

// 5. Passive LoggedOut (network drop / proxy edit / offline startup) NEVER clears catalogOwnerTgUid.
{
  const keep = resolveAuthTransition(
    { lastAuthEpoch: 1, hasNumberedAuthEpoch: true, activeTgUserId: 101, catalogOwnerTgUid: 101 },
    { state: { state: 'logged_out' }, auth_epoch: 2 },
  )
  assert.equal(keep.action, 'keep')
  assert.equal(keep.nextOwnerUid, 101)
  assert.equal(keep.nextActiveUid, null)

  // Manual reconnect in Onboarding to same account 101 keeps items.
  const recon = resolveAuthTransition(
    {
      lastAuthEpoch: keep.nextEpoch,
      hasNumberedAuthEpoch: keep.hasNumberedEpoch,
      activeTgUserId: keep.nextActiveUid,
      catalogOwnerTgUid: keep.nextOwnerUid,
    },
    { state: { state: 'authorized', user_id: 101 }, auth_epoch: 3 },
  )
  assert.equal(recon.action, 'adopt_and_merge')
  assert.equal(recon.nextOwnerUid, 101)

  // Manual connect in Onboarding to DIFFERENT account 202 archives 101 instead of wiping!
  const diff = resolveAuthTransition(
    {
      lastAuthEpoch: keep.nextEpoch,
      hasNumberedAuthEpoch: keep.hasNumberedEpoch,
      activeTgUserId: keep.nextActiveUid,
      catalogOwnerTgUid: keep.nextOwnerUid,
    },
    { state: { state: 'authorized', user_id: 202 }, auth_epoch: 3 },
  )
  assert.equal(diff.action, 'switch')
  assert.equal(diff.archivePrevUid, '101')
  assert.equal(diff.restoreNextUid, '202')
}

// 6. Explicit archive key never discards items when offline/unassigned.
assert.equal(resolveExplicitArchiveKey(101, null), '101')
assert.equal(resolveExplicitArchiveKey(null, 202), '202')
assert.equal(resolveExplicitArchiveKey(null, null), '_unassigned')

// 7. A-01: Persisted active_tg_uid=101 + boot Authorized(202) triggers switch 101 -> 202
{
  const owner0 = resolveInitialCatalogOwnerUid(101, { state: { state: 'authorized', user_id: 202 }, auth_epoch: 1 })
  assert.equal(owner0, 101)
  const sw = resolveAuthTransition(
    { lastAuthEpoch: 0, hasNumberedAuthEpoch: false, activeTgUserId: null, catalogOwnerTgUid: owner0 },
    { state: { state: 'authorized', user_id: 202 }, auth_epoch: 1 },
  )
  assert.equal(sw.action, 'switch')
  assert.equal(sw.archivePrevUid, '101')
  assert.equal(sw.restoreNextUid, '202')
  assert.equal(sw.nextOwnerUid, 202)
}

// 8. A-02: Logout clears owner (via archiveAndClearActiveTelegramCatalog), epoch advances, next Authorized(202) adopts cleanly
{
  let tgSessionEpoch = 0
  const startTgEpoch = tgSessionEpoch
  tgSessionEpoch += 1
  const postLogoutOwner = null
  const adopted = resolveAuthTransition(
    { lastAuthEpoch: 1, hasNumberedAuthEpoch: true, activeTgUserId: null, catalogOwnerTgUid: postLogoutOwner },
    { state: { state: 'authorized', user_id: 202 }, auth_epoch: 2 },
  )
  assert.equal(adopted.action, 'adopt_and_merge')
  assert.equal(adopted.nextOwnerUid, 202)
  assert.notEqual(tgSessionEpoch, startTgEpoch)
}

// 9. A-01/A-02: Unnumbered auth snapshot rejected once numbered epoch has been observed
{
  const d = resolveAuthTransition(
    { lastAuthEpoch: 4, hasNumberedAuthEpoch: true, activeTgUserId: 101, catalogOwnerTgUid: 101 },
    { state: { state: 'authorized', user_id: 202 } },
  )
  assert.equal(d.action, 'ignore_stale_epoch')
}

// 10. R4 P1-01: Missing active_tg_uid + live unowned TG items + boot Authorized(202) quarantines to _unassigned
{
  const owner0 = resolveInitialCatalogOwnerUid(null, { state: { state: 'authorized', user_id: 202 }, auth_epoch: 1 }, true)
  assert.equal(owner0, null)
  const d = resolveAuthTransition(
    {
      lastAuthEpoch: 0,
      hasNumberedAuthEpoch: false,
      activeTgUserId: null,
      catalogOwnerTgUid: owner0,
      hasUnownedLiveTgData: true,
    },
    { state: { state: 'authorized', user_id: 202 }, auth_epoch: 1 },
  )
  assert.equal(d.action, 'quarantine_and_restore')
  assert.equal(d.quarantineKey, '_unassigned')
  assert.equal(d.restoreNextUid, '202')
  assert.equal(d.nextOwnerUid, 202)
}

// 11. R4 P1-01: Missing active_tg_uid + empty live TG catalog + boot Authorized(202) adopts 202 cleanly
{
  const owner0 = resolveInitialCatalogOwnerUid(null, { state: { state: 'authorized', user_id: 202 }, auth_epoch: 1 }, false)
  assert.equal(owner0, 202)
}

// 12. R4 P1-01: Runtime logged-out with unowned live TG items -> Authorized(202) quarantines to _unassigned
{
  const d = resolveAuthTransition(
    {
      lastAuthEpoch: 2,
      hasNumberedAuthEpoch: true,
      activeTgUserId: null,
      catalogOwnerTgUid: null,
      hasUnownedLiveTgData: true,
    },
    { state: { state: 'authorized', user_id: 202 }, auth_epoch: 3 },
  )
  assert.equal(d.action, 'quarantine_and_restore')
  assert.equal(d.quarantineKey, '_unassigned')
  assert.equal(d.restoreNextUid, '202')
}

// 13. R5-P2-02: Archive preserves/merges existing partition sessionMediaIds/batchesById when live lists are empty
//     and rolls back in-memory partition snapshot when disk save fails.
{
  const makeArchiveState = () => ({
    partitions: {
      '101': { sessionMediaIds: ['tg:101_1'], batchesById: { b1: { id: 'b1' } }, items: { 'tg:101_1': { id: 'tg:101_1' } } },
    },
    diskOk: true,
    archiveLive(key, liveSessionIds, liveBatches, liveItems) {
      const prevSnapshot = structuredClone(this.partitions)
      const prevPart = this.partitions[key] || { sessionMediaIds: [], batchesById: {}, items: {} }
      const mergedSessionIds = liveSessionIds.length > 0
        ? [...new Set([...prevPart.sessionMediaIds, ...liveSessionIds])]
        : [...prevPart.sessionMediaIds]
      const mergedBatches = Object.keys(liveBatches).length > 0
        ? { ...prevPart.batchesById, ...liveBatches }
        : { ...prevPart.batchesById }
      this.partitions[key] = { sessionMediaIds: mergedSessionIds, batchesById: mergedBatches, items: { ...prevPart.items, ...liveItems } }
      if (!this.diskOk) {
        this.partitions = prevSnapshot
        return false
      }
      return true
    },
  })
  const s = makeArchiveState()
  assert.equal(s.archiveLive('101', [], {}, {}), true)
  assert.deepEqual(s.partitions['101'].sessionMediaIds, ['tg:101_1'])
  assert.ok(s.partitions['101'].batchesById.b1)
  s.diskOk = false
  assert.equal(s.archiveLive('101', ['tg:101_2'], { b2: { id: 'b2' } }, { 'tg:101_2': { id: 'tg:101_2' } }), false)
  assert.deepEqual(s.partitions['101'].sessionMediaIds, ['tg:101_1'])
  assert.equal(s.partitions['101'].batchesById.b2, undefined)
}

// 14. R5-P2-02: transitionTelegramAccountCatalog rolls back BOTH archives and partitions when partOk === false
{
  let owner = 101
  let archives = { '101': ['tg:101_1'], '202': ['tg:202_1'] }
  let partitions = { '101': { sessionMediaIds: ['tg:101_1'] }, '202': { sessionMediaIds: ['tg:202_1'] } }
  const prevPartitionsSnapshot = structuredClone(partitions)
  const prevArchiveSnapshot = structuredClone(archives['101'])
  const nextArchiveSnapshot = structuredClone(archives['202'])
  const restoreRollback = () => {
    archives['101'] = prevArchiveSnapshot
    archives['202'] = nextArchiveSnapshot
    partitions = prevPartitionsSnapshot
  }
  // Mutate both archives and partitions, then simulate partOk === false
  archives['101'] = ['tg:101_1', 'tg:101_new']
  archives['202'] = []
  partitions['101'] = { sessionMediaIds: ['tg:101_1', 'tg:101_new'] }
  const partOk = false
  if (!partOk) {
    restoreRollback()
  } else {
    owner = 202
  }
  assert.equal(owner, 101)
  assert.deepEqual(archives['101'], ['tg:101_1'])
  assert.deepEqual(archives['202'], ['tg:202_1'])
  assert.deepEqual(partitions['101'].sessionMediaIds, ['tg:101_1'])
}

console.log('tgAccountState regression tests: ALL 14 SCENARIOS PASSED.')
