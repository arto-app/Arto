//! The licences of the editor themes, read back from the built executable:
//! what a user holds when there is nothing but the one file.
#![cfg(feature = "cli")]

use std::process::{Command, Output};

fn arto_page(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_arto-page"))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn the_executable_prints_the_theme_licences_it_carries() {
    let output = arto_page(&["--theme-licenses"]);

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        arto_page::theme_licenses()
    );
}

#[test]
fn a_page_still_needs_a_file_to_render() {
    let output = arto_page(&[]);

    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
}

#[test]
fn the_licences_are_not_asked_for_together_with_a_page() {
    let output = arto_page(&["--theme-licenses", "README.md"]);

    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
}
