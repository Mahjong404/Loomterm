#!/bin/sh
set -eu
run_tests() {
    case "$(uname -s)" in
        MINGW*|MSYS*)
            set -- --skip defterm::tests::the_default_is_made_read_and_restored_under_its_keys \
                --skip defterm::tests::restore_leaves_another_terminal_chosen \
                --skip registry:: \
                --skip explorer::tests::the_menu_and_path_are_added_read_and_removed_under_their_keys \
                --skip explorer::tests::an_expandable_entry_naming_the_folder_is_the_folder
            ;;
    esac
    cargo test --locked --workspace -- --test-threads=1 "$@"
}

case "${1:-all}" in
    test) run_tests ;;
    all)
        cargo fmt --all -- --check
        cargo clippy --locked --workspace --all-targets -- -D warnings
        run_tests
        cargo build --locked
        ;;
    *) echo "Usage: scripts/check.sh [all|test]" >&2; exit 2 ;;
esac
