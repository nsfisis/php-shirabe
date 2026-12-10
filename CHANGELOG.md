# Changelog

## Unreleased

* Follows Composer 2.10.0
* Supports Composer 2.10's `policy` config and command: filter lists block malware and other flagged package versions on `update` and `install`, and `audit` reports them.
* Falling back to a source checkout when a dist download fails is disabled unless the `source-fallback` config is enabled, as in Composer 2.10.
* PHP warnings and notices raised by plugins and scripts are turned into exceptions, and deprecation notices are reported, as in Composer.
* HTTP downloads honor the proxy settings, the TLS options, and `COMPOSER_IPRESOLVE`.
* Environment variables and the working directory that plugins and scripts set are synchronized with Shirabe as well.
* Many bug fixes.


## v0.2.0 (based on Composer 2.9.7)

* Prebuilt binaries for Linux (x86_64, aarch64) and macOS (aarch64) are attached to GitHub releases.
* More plugins newly work: `composer/installers`, `dealerdirect/phpcodesniffer-composer-installer`, `symfony/runtime`, etc.
* Non-UTF-8 strings (paths, package metadata, process output, etc.) are no longer corrupted.
* Builds and passes the test suite on macOS. It has not been tested in actual use.
* Many bug fixes.


## v0.1.0 (based on Composer 2.9.7)

First release!

Most commands *do* work as Composer. The support for plugins and scripts are currently limited.
