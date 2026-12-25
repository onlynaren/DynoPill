use std::{env,path::PathBuf,process::Command};
fn main(){
    for file in ["settings.cs","windows-services.cs","theme.xaml","assets/dynopill.ico","assets/dynopill.rc"]{
        println!("cargo:rerun-if-changed={file}");
    }
    let framework=PathBuf::from(env::var_os("WINDIR").unwrap()).join(r"Microsoft.NET\Framework64\v4.0.30319");
    let out=PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("DynoPillSettings.dll");
    let mut c=Command::new(framework.join("csc.exe"));
    c.args(["/nologo","/optimize+","/target:library","/platform:x64","/resource:theme.xaml,theme","/resource:assets/dynopill.ico,app-icon","/r:System.Xaml.dll"]);
    for dll in ["PresentationCore","PresentationFramework","WindowsBase"]{
        c.arg(format!("/r:{}",framework.join("WPF").join(format!("{dll}.dll")).display()));
    }
    assert!(c.arg(format!("/out:{}",out.display())).args(["settings.cs","windows-services.cs"]).status().unwrap().success());

    let resource = out.with_file_name("dynopill.res");
    let status = if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        Command::new("rc.exe").arg("/nologo").arg("/fo").arg(&resource)
            .arg("assets/dynopill.rc").status()
    } else {
        Command::new("windres.exe").args(["-i", "assets/dynopill.rc", "-O", "coff", "-o"])
            .arg(&resource).status()
    };
    assert!(status.expect("Windows resource compiler is required (rc or windres)").success());
    println!("cargo:rustc-link-arg-bin=dynopill={}",resource.display());
}
