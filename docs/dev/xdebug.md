# Xdebug

Composer restarts itself without Xdebug, because Xdebug makes PHP several times slower. Shirabe
itself does not run on PHP, but the PHP worker it spawns for plugins, scripts and platform queries
does, and Shirabe disables Xdebug there as Composer does for itself.

Instead of restarting with a temporary INI file as Composer does, Shirabe spawns the worker with
`-d xdebug.mode=off` and `XDEBUG_MODE=off`. Composer also sets `xdebug.show_exception_trace` and
`xdebug.scream` to `0` when Xdebug is loaded; Shirabe always passes both, even when Xdebug stays
enabled.

## Enabling Xdebug in Shirabe's PHP worker

As in Composer, setting `COMPOSER_ALLOW_XDEBUG` to `1` leaves Xdebug enabled:

```
$ COMPOSER_ALLOW_XDEBUG=1 shirabe install
```

## Xdebug 2 support

Xdebug 2 has neither `xdebug.mode` nor `XDEBUG_MODE`, so Shirabe does not disable it, whereas
Composer does. The performance penalty is small, since Shirabe's CPU-heavy work runs in Rust.
