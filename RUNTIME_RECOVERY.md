# Runtime errors during playtesting

Recoverable errors must let the player continue. The owning subsystem repairs
or declines the affected operation, records the original error and the action
taken, and publishes the diagnostic through the shared accuracy log. The game
and viewer show that diagnostic in a temporary top-left toast. This applies to
all subsystems, whether or not the playtest recorder is running.

Use `World::accuracy_limitation`, `World::refuse_accuracy`, or
`PlaybackSession::record_preview_limitation` after establishing the owner's
continuation. The application sends those diagnostics to `accuracy_log::record`;
do not add a separate toast or file writer for each kind of failure. Logs retain
the reason, tick, map, script context when available, recurrence count and
continuation. Repeated reports are rate limited and the toast queue is bounded.

New failures should not stop the game merely because behavior is incomplete or
not yet qualified against the original. Prefer declining an optional effect,
retaining a valid existing resource, retrying an owned pending operation, or
reinitializing a failed subsystem when its state can be restored consistently.
Keep the original error visible in diagnostics even when recovery succeeds.

Do not catch an arbitrary error after a partially applied game frame and run
the next frame as though it succeeded. Recovery must account for pending waits,
callbacks, resource ownership and any already-applied side effects. If the
owner cannot establish a usable continuation, retain the last complete boundary
and report the failure. Strict validation mode remains available for accuracy
investigation and intentionally refuses preview fallbacks.

The map sound-bank recovery is an example: immutable preparation may be stale
while an independent audio credit finishes loading. Repeated preparation of an
already-selected bank is idempotent; an actual ReadyData request takes precedence
over the old map's Play demand. If conflicting preparation still arrives, the
sound owner can discard a stale admission or replace an unselected preparation
without discarding a real RPC, keyed voices or the next source credit. That
repair emits SC17 with its original reason and recovery action.
