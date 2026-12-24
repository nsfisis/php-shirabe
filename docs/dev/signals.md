# Signals

## In Composer core

PHP code can handle signals through `Seld\Signal\SignalHandler`, through Symfony Console's
`SignalRegistry` and `SignalableCommandInterface`, or through PHP built-ins such as
`pcntl_signal()`. Composer itself only uses `SignalHandler`, and Shirabe ports that use.

The difference lies in when the abort starts. PHP checks for a pending signal on every function
call and at the end of every loop iteration, so Composer's handler runs almost as soon as the signal
arrives. Rust has no such mechanism, and Shirabe checks for a signal only at checkpoints placed by
hand, which are far coarser. More work runs before the abort starts, so stopping a command with
`Ctrl+C` can take longer than with Composer (see
[known incompatibilities](../known-incompatibilities.md)).

The handler that surrounds the whole command and tells the terminal that the program is gone is the
exception: no checkpoint would notice the signal in an arbitrary command. `TerminationOutput`
prepares what to write in advance and lets the signal handler itself write it and terminate the
process. A `SignalSubscription` made during the command takes precedence over it while it is alive.

## In plugins and scripts

Shirabe treats signal handling in plugins and scripts as undefined behavior, and neither prevents it
nor handles it specially. There are two reasons.

First, plugins and scripts run in a PHP worker process separate from Shirabe's Rust process, which
makes reproducing Composer's behavior hard.

Second, Composer itself does not account for plugins and scripts that handle signals.
`SignalHandler` replaces any existing handler unconditionally, so a handler that a plugin or script
installs through Symfony Console or a PHP built-in is lost as soon as Composer reaches code that uses
`SignalHandler`.

This may change if a legitimate use case turns up.
