fn main() {
    #[cfg(windows)]
    {
        tauri_build::build();
        println!("cargo:rerun-if-changed=native/office.cpp");
        cc::Build::new()
            .cpp(true)
            // The standalone C++ COM bridge owns and destroys its own STL objects.
            // A plain Windows installation may not have MSVCP140.dll.
            .static_crt(true)
            .file("native/office.cpp")
            .flag_if_supported("/std:c++17")
            .flag_if_supported("/EHsc")
            .flag_if_supported("/utf-8")
            .compile("eqsoffice");
        for lib in ["ole32", "oleaut32", "wtsapi32", "user32", "uuid"] {
            println!("cargo:rustc-link-lib={lib}");
        }
    }
}
