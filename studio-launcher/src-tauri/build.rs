fn main() {
    println!("cargo:rerun-if-changed=../ui");
    println!("cargo:rerun-if-changed=../ui/index.html");
    println!("cargo:rerun-if-changed=../ui/styles.css");
    println!("cargo:rerun-if-changed=../ui/app.js");
    println!("cargo:rerun-if-changed=../ui/assets/mark.png");
    println!("cargo:rerun-if-changed=icons/icon.png");
    println!("cargo:rerun-if-changed=icons/icon.ico");
    tauri_build::build();
}
