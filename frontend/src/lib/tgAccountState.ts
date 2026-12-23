export interface AuthSnapshotLike {
  state: { state: string; user_id?: number }
  auth_epoch?: number
}

export type AuthTransitionAction =
  | { action: 'ignore_stale_epoch' }
  | { action: 'keep'; nextOwnerUid: number | null; nextActiveUid: number | null; nextEpoch: number; hasNumberedEpoch: boolean }
  | {
      action: 'adopt_and_merge'
      nextOwnerUid: number
      nextActiveUid: number
      mergeUid: string
      nextEpoch: number
      hasNumberedEpoch: boolean
    }
  | {
      action: 'switch'
      nextOwnerUid: number
      nextActiveUid: number
      archivePrevUid: string
      restoreNextUid: string
      nextEpoch: number
      hasNumberedEpoch: boolean
    }
  | {
      action: 'quarantine_and_restore'
      nextOwnerUid: number
      nextActiveUid: number
      quarantineKey: '_unassigned'
      restoreNextUid: string
      nextEpoch: number
      hasNumberedEpoch: boolean
    }

export interface EpochState {
  lastAuthEpoch: number
  hasNumberedAuthEpoch: boolean
  activeTgUserId: number | null
  catalogOwnerTgUid: number | null
  hasUnownedLiveTgData?: boolean
}

/**
 * Pure state machine deciding how an incoming Telegram auth snapshot updates
 * live connection state and unarchived Telegram catalog ownership.
 *
 * Core invariants (fixes OP56-R2-P0-01, OP56-P1-11 & R4 P1-01):
 * 1. Passive `LoggedOut` (cold start before session restore, network drop, proxy edit)
 *    NEVER clears the live Telegram catalog or resets `catalogOwnerTgUid`.
 * 2. `Authorized(X)` when `catalogOwnerTgUid` is `null` AND there is existing unowned live
 *    Telegram data MUST quarantine it into `_unassigned` and only restore `X`'s archive.
 * 3. `Authorized(X)` when `catalogOwnerTgUid` is `X` (or `null` with no unowned live data)
 *    adopts ownership into `X` and merges any archived entries for `X`.
 * 4. `Authorized(X)` when `catalogOwnerTgUid` is a DIFFERENT non-null UID `Y`
 *    triggers an archive-and-swap transition (`Y -> X`).
 */
export function resolveAuthTransition(
  current: EpochState,
  incoming: AuthSnapshotLike,
): AuthTransitionAction {
  let nextEpoch = current.lastAuthEpoch
  let hasNumberedEpoch = current.hasNumberedAuthEpoch
  if (typeof incoming.auth_epoch === 'number') {
    if (hasNumberedEpoch && incoming.auth_epoch < current.lastAuthEpoch) {
      return { action: 'ignore_stale_epoch' }
    }
    hasNumberedEpoch = true
    nextEpoch = incoming.auth_epoch
  } else if (hasNumberedEpoch) {
    return { action: 'ignore_stale_epoch' }
  }

  const nextActiveUid =
    incoming.state.state === 'authorized' && typeof incoming.state.user_id === 'number'
      ? incoming.state.user_id
      : null

  if (nextActiveUid === null) {
    return {
      action: 'keep',
      nextOwnerUid: current.catalogOwnerTgUid,
      nextActiveUid: null,
      nextEpoch,
      hasNumberedEpoch,
    }
  }

  const prevOwnerUid = current.catalogOwnerTgUid
  if (prevOwnerUid === null && current.hasUnownedLiveTgData) {
    return {
      action: 'quarantine_and_restore',
      nextOwnerUid: nextActiveUid,
      nextActiveUid,
      quarantineKey: '_unassigned',
      restoreNextUid: String(nextActiveUid),
      nextEpoch,
      hasNumberedEpoch,
    }
  }
  if (prevOwnerUid === null || prevOwnerUid === nextActiveUid) {
    return {
      action: 'adopt_and_merge',
      nextOwnerUid: nextActiveUid,
      nextActiveUid,
      mergeUid: String(nextActiveUid),
      nextEpoch,
      hasNumberedEpoch,
    }
  }

  return {
    action: 'switch',
    nextOwnerUid: nextActiveUid,
    nextActiveUid,
    archivePrevUid: String(prevOwnerUid),
    restoreNextUid: String(nextActiveUid),
    nextEpoch,
    hasNumberedEpoch,
  }
}

export function resolveInitialCatalogOwnerUid(
  persistedActiveTgUid: number | null | undefined,
  bootAuth: AuthSnapshotLike,
  hasLiveTgItems = false,
): number | null {
  if (typeof persistedActiveTgUid === 'number' && Number.isFinite(persistedActiveTgUid)) {
    return persistedActiveTgUid
  }
  if (!hasLiveTgItems && bootAuth.state.state === 'authorized' && typeof bootAuth.state.user_id === 'number') {
    return bootAuth.state.user_id
  }
  return null
}

/**
 * Computes the archive slot key when the user explicitly logs out or starts adding
 * a new account, ensuring unarchived Telegram items are never silently discarded.
 */
export function resolveExplicitArchiveKey(
  catalogOwnerTgUid: number | null,
  activeTgUserId: number | null,
): string {
  const uid = catalogOwnerTgUid ?? activeTgUserId
  return uid !== null ? String(uid) : '_unassigned'
}
