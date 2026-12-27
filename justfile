help:
    @just --list

check profile="default": lint clippy (test profile)

lint: setup
    ./scripts/linters/lint

clippy: setup
    cargo clippy --tests

test profile="default": setup
    cargo nextest run --profile {{ profile }}
    cargo test --doc

fmt:
    treefmt

setup: fetch-fixtures
    #!/usr/bin/env bash
    set -euo pipefail
    if [[ ! -f composer/vendor/autoload.php ]]; then
        composer install --no-dev --working-dir=composer
    fi
    if [[ ! -f scripts/linters/vendor/autoload.php ]]; then
        composer install --working-dir=scripts/linters
    fi
    if [[ ! -f scripts/plugin-class-classifier/vendor/autoload.php ]]; then
        composer install --working-dir=scripts/plugin-class-classifier
    fi
    if [[ ! -f scripts/plugin-stub-generator/vendor/autoload.php ]]; then
        composer install --working-dir=scripts/plugin-stub-generator
    fi

fetch-fixtures:
    #!/usr/bin/env bash
    set -euo pipefail
    for fetch in crates/shirabe/tests/plugin/fixtures/*/fetch; do
        "$fetch"
    done
