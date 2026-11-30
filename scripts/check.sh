#!/bin/sh
set -eu
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
case "$(uname -s)" in
    MINGW*|MSYS*)
        set -- --skip defterm::tests::the_default_is_made_read_and_restored_under_its_keys \
            --skip defterm::tests::restore_leaves_another_terminal_chosen \
            --skip registry:: \
            --skip explorer::tests::the_menu_and_path_are_added_read_and_removed_under_their_keys \
            --skip explorer::tests::an_expandable_entry_naming_the_folder_is_the_folder
        ;;
    *) set -- ;;
esac
cargo test --locked -- --test-threads=1 "$@"
cargo build --locked
