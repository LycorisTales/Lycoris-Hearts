# Runtime recovery

The user's playtesting preference is to keep playing after recoverable errors.
When an owning subsystem can preserve or restore usable state, continue through
that recovery, log the original error and the action taken, and use the shared
top-left diagnostic toast. Apply this across subsystems, not just audio.

Do not add fatal stops solely for incomplete accuracy when a usable continuation
exists. Do not swallow arbitrary errors after partially applied frames either;
unrecoverable state must still be reported. Preserve strict validation mode.
See [RUNTIME_RECOVERY.md](RUNTIME_RECOVERY.md) for the shared path.
