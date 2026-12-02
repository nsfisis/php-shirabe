# Composer runtime bundle

Plugins and scripts expect the PHP classes of Composer and of the packages it depends on to be
available. Shirabe embeds these PHP sources in the executable at build time.

## Building and embedding the bundle

Shirabe archives the PHP sources and resources of Composer and its dependencies into a phar, and
embeds it in the executable. The archive also holds `shirabe/bundle-id`, a hash over all the files
it contains, which identifies the bundle and which the PHP worker reads back to check that it can
use the bundle.

### Phar signature

The bundle has no phar signature, because a signature has to sit at the end of the file and the
bundle does not sit at the end of the executable. The worker is therefore started with
`-d phar.require_hash=0`, and restores the setting to `1` right after opening the bundle, so that
the phars the rest of the process opens are still verified. PHP caches the verification result per
file, so the bundle is not verified again.

### `__HALT_COMPILER();` tokens

PHP finds the start of a phar's contents by the first `__HALT_COMPILER();` token, matched without
regard to case. The executable must therefore contain the token nowhere except in the bundle.

## Accessing files at runtime

The worker opens the bundle straight out of the executable. When it cannot, for example because PHP
has no phar extension, Shirabe extracts the bundle once into
`<Composer's cache directory>/runtime/<bundle id>` and loads the runtime from there instead. For
development, the environment variable `SHIRABE_COMPOSER_PHP_DIR` makes Shirabe use a Composer
checkout instead of the bundle.
