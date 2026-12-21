use std::{env,path::PathBuf,process::Command};
fn main(){
    for file in ["settings.cs","theme.xaml"]{println!("cargo:rerun-if-changed={file}");}
    let framework=PathBuf::from(env::var_os("WINDIR").unwrap()).join(r"Microsoft.NET\Framework64\v4.0.30319");
    let out=PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("DynoPillSettings.dll");
    let mut c=Command::new(framework.join("csc.exe"));
    c.args(["/nologo","/optimize+","/target:library","/platform:x64","/resource:theme.xaml,theme","/r:System.Xaml.dll"]);
    for dll in ["PresentationCore","PresentationFramework","WindowsBase"]{
        c.arg(format!("/r:{}",framework.join("WPF").join(format!("{dll}.dll")).display()));
    }
    assert!(c.arg(format!("/out:{}",out.display())).arg("settings.cs").status().unwrap().success());
}
