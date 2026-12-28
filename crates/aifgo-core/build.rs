//! 新增或更換辨識圖後，要重新編譯才會包進程式。

fn main() {
    println!("cargo:rerun-if-changed=assets/templates");
}
