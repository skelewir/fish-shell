#[cfg(windows)]
extern crate fish_winposix_std as std;

use fish::builtins::fish_indent;

fn main() {
    fish_indent::main();
}
