#[cfg(windows)]
extern crate fish_winposix_std as std;

use fish::builtins::fish_key_reader;

fn main() {
    fish_key_reader::main();
}
