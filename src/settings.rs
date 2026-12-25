use super::*;
use std::collections::HashMap;

pub const APPLY:u32=WM_APP+81;
thread_local!{
    static VALUES:RefCell<HashMap<String,String>>=RefCell::new(HashMap::new());

    static TRAY_VISIBLE:Cell<bool>=const{Cell::new(true)};
    pub static CAN_HIDE:Cell<bool>=const{Cell::new(false)};
}
pub fn number(key:&str,default:i32,min:i32,max:i32)->i32{
    VALUES.with_borrow(|v|v.get(key).and_then(|s|s.parse().ok()).unwrap_or(default).clamp(min,max))
}
pub fn yes(key:&str)->bool{number(key,1,0,1)!=0}

#[cfg(test)]
pub fn set_test_value(key: &str, value: &str) {
    VALUES.with_borrow_mut(|values| values.insert(key.into(), value.into()));
}
pub fn order()->String{VALUES.with_borrow(|v|v.get("order").cloned().unwrap_or_else(||"01234".into()))}
pub fn gap()->i32{number("gap",8,0,48)}
pub fn seconds()->bool{number("seconds",0,0,1)!=0}
pub fn persist()->bool{number("persist",1,0,1)!=0}

pub fn data_dir() -> Option<PathBuf> {
    let base = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    let current = base.join("DynoPill");
    let legacy = base.join("OpenIsland");
    Some(if !current.exists() && legacy.is_dir() { legacy } else { current })
}

pub fn migrate_data_dir() {
    let Some(base) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) else { return };
    let current = base.join("DynoPill");
    let legacy = base.join("OpenIsland");
    if !current.exists() && legacy.is_dir() {
        let _ = std::fs::rename(legacy, current);
    }
}
fn color(k:&str,d:u32)->u32{
    VALUES.with_borrow(|v|v.get(k).and_then(|s|s.strip_prefix('#')).filter(|s|s.len()==6).and_then(|s|u32::from_str_radix(s,16).ok()).unwrap_or(d))
}
pub fn bgr(rgb:u32)->u32{(rgb&255)<<16|(rgb&0xff00)|(rgb>>16)&255}
pub fn bg()->u32{color("background",0)}
pub fn accent()->u32{bgr(desktop::ACCENT.get())}
pub fn text_color()->u32{let c=bg();if (c>>16)*299+((c>>8)&255)*587+(c&255)*114>150000{0x151515}else{0xffffff}}
pub fn card(top:bool)->u32{
    let style=number("finish",1,0,2);
    let base=if style==0{16}else if top{21}else{17};
    let tint=if style==2{number("tint",0,0,100) as u32}else{0};
    let a=accent();
    let channel=|shift:u32|base+(((a>>shift)&255)*tint/340);
    0xff000000|channel(16)<<16|channel(8)<<8|channel(0)
}
pub unsafe fn load(){
    let Some(path) = data_dir().map(|dir| dir.join("appearance.ini")) else { return };
    let Ok(text)=std::fs::read_to_string(path)else{return};
    VALUES.set(text.lines().filter_map(|s|s.split_once('=')).map(|(a,b)|(a.to_string(),b.to_string())).collect());
    POS.set(number("position",1,0,2));
    desktop::SCREEN.set(number("screen",0,0,64) as usize);
    desktop::SCALE.set(number("scale",100,85,150));
    desktop::ACCENT.set(bgr(color("accent",0xD8D8D8)));
    ALPHA.set((number("opacity",100,45,100)*255/100) as u8);
    ENABLE_HOVER.set(yes("hover"));
    DELAY.set(number("delay",180,100,1500) as u128);
    DURATION.set(number("expiry",2880,1,2880) as u64*60);
    desktop::AWARE.set(yes("fullscreen"));
}
pub unsafe fn apply(h:HWND){
    let was=persist();
    load();
    if was!=persist(){sysctrl::save_shelf();}
    if !yes("drops"){incoming::reset();}
    let desired=yes("tray")||!CAN_HIDE.get();
    if desired!=TRAY_VISIBLE.get() && tray(h,if desired{NIM_ADD}else{NIM_DELETE}){TRAY_VISIBLE.set(desired)}
    layout(h,true);layout(PANEL.get(),false);
    minute(h);expire();refresh();
}
pub unsafe fn launch(){
    let h=CLOCK.get();
    if PRIVATE.get(){return}
    // Finish hiding the dashboard before Settings takes foreground focus.
    show(false);
    let existing=FindWindowW(null(),w!("DynoPill Settings"));
    if !existing.is_null(){SetForegroundWindow(existing);return;}
    let args=format!("{}|{}|position={}|opacity={}|delay={}|expiry={}|hover={}|screen={}|scale={}|accent=#{:06X}",h as usize,desktop::screens().len(),POS.get(),ALPHA.get() as i32*100/255,DELAY.get(),DURATION.get()/60,ENABLE_HOVER.get() as i32,desktop::SCREEN.get(),desktop::SCALE.get(),accent());
    let Ok(exe)=std::env::current_exe()else{return};
    if let Err(e)=std::process::Command::new(exe).args(["--settings",&args]).spawn(){
        MessageBoxW(h,wide(&e.to_string()).as_ptr(),w!("Settings could not open"),MB_ICONERROR);
    }
}
pub fn run_settings_helper(args:&str){
    unsafe{
        if let Err(e)=managed(args){
            MessageBoxW(null_mut(),wide(&e).as_ptr(),w!("Settings could not open"),MB_ICONERROR);
            return;
        }
        // Keep helper alive only while the WPF window is open so CLR memory exits with it.
        while !FindWindowW(null(),w!("DynoPill Settings")).is_null(){
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    }
}
unsafe fn managed(args:&str)->Result<(),String>{
    execute_managed(w!("DynoPillSettings"),w!("Open"),args,true).map(|_|())
}
pub fn run_word_helper(args:&str)->i32{
    windows_service(w!("ConvertWord"),args).unwrap_or(-1)
}
pub fn windows_service(method: *const u16, args: &str)->Result<i32,String>{
    unsafe {execute_managed(w!("DynoPillWindowsServices"),method,args,false)}
}
unsafe fn execute_managed(class:*const u16,method:*const u16,args:&str,fonts:bool)->Result<i32,String>{
    static RUNTIME:std::sync::Mutex<Option<usize>>=std::sync::Mutex::new(None);
    let mut state=RUNTIME.lock().map_err(|_|"Windows runtime startup failed")?;
    let runtime=if let Some(r)=*state{r as *mut c_void}else{
        let mut r=null_mut();
        let cls=GUID::from_u128(0x90f1a06e_7712_4762_86b5_7a5eba6bdb02);
        let iid=GUID::from_u128(0x90f1a06c_7712_4762_86b5_7a5eba6bdb02);
        let lib=LoadLibraryExW(w!("mscoree.dll"),null_mut(),LOAD_LIBRARY_SEARCH_SYSTEM32);
        if lib.is_null(){return Err("Windows .NET Framework unavailable.".into())}
        let symbol=GetProcAddress(lib,c"CorBindToRuntimeEx".as_ptr().cast()).ok_or("Settings runtime unavailable")?;
        let bind:unsafe extern "system" fn(*const u16,*const u16,u32,*const GUID,*const GUID,*mut *mut c_void)->i32=std::mem::transmute(symbol);
        if bind(w!("v4.0.30319"),w!("wks"),0,&cls,&iid,&mut r)<0{return Err("Windows .NET Framework could not start.".into())}
        let table=*(r as *const *const usize);
        let start:unsafe extern "system" fn(*mut c_void)->i32=std::mem::transmute(*table.add(3));
        if start(r)<0{return Err("Settings runtime failed to start.".into())}
        *state=Some(r as usize);r
    };
    let folder=data_dir().ok_or("Local app data folder unavailable.")?.join("runtime/0.2-settings");
    std::fs::create_dir_all(&folder).map_err(|e|e.to_string())?;
    let bytes=include_bytes!(concat!(env!("OUT_DIR"),"/DynoPillSettings.dll"));
    use std::hash::{Hash,Hasher};
    let mut hash=std::collections::hash_map::DefaultHasher::new();bytes.hash(&mut hash);
    let path=folder.join(format!("DynoPillSettings-{:x}.dll",hash.finish()));
    if std::fs::read(&path).ok().as_deref()!=Some(bytes.as_slice()){std::fs::write(&path,bytes).map_err(|e|e.to_string())?;}
    if fonts {
        let font_folder = folder.join("fonts");
        std::fs::create_dir_all(&font_folder).map_err(|e| e.to_string())?;
        for (name, data) in sysctrl::BUNDLED_FONTS {
            let font = font_folder.join(name);
            if std::fs::read(&font).ok().as_deref() != Some(*data) {
                std::fs::write(&font, data).map_err(|e| e.to_string())?;
            }
        }
    }
    drop(state);
    let table=*(runtime as *const *const usize);
    let execute:unsafe extern "system" fn(*mut c_void,*const u16,*const u16,*const u16,*const u16,*mut u32)->i32=std::mem::transmute(*table.add(11));
    let mut result=0;
    let hr=execute(runtime,wide(&path.to_string_lossy()).as_ptr(),class,method,wide(args).as_ptr(),&mut result);
    if hr<0{Err(format!("Windows service failed to load ({hr:08X})."))}else{Ok(result as i32)}
}
pub fn time()->String{
    let mut buf=[0;96];
    let twelve=match number("format",0,0,2){
        1=>true,2=>false,_=>{let mut field=[0;4];unsafe{GetLocaleInfoEx(null(),LOCALE_ITIME,field.as_mut_ptr(),4);}field[0]==48}};
    let fmt=wide(&format!("{}{}{}",if twelve{"h:mm"}else{"HH:mm"},if seconds(){":ss"}else{""},if twelve&&yes("ampm"){" tt"}else{""}));
    let n=unsafe{GetTimeFormatEx(null(),0,null(),fmt.as_ptr(),buf.as_mut_ptr(),96)};
    String::from_utf16_lossy(&buf[..(n-1).max(0) as usize])
}
pub fn date()->String{
    let fmt=match number("date",1,0,3){0=>return String::new(),1=>w!("ddd d MMM"),2=>w!("d MMM yyyy"),_=>w!("ddd, MMM d")};
    let mut b=[0;96];let n=unsafe{GetDateFormatEx(null(),0,null(),fmt,b.as_mut_ptr(),96,null())};
    String::from_utf16_lossy(&b[..(n-1).max(0) as usize])
}


#[test]
fn embedded_settings_window(){
unsafe{
managed("0|1").unwrap();
let win=FindWindowW(null(),w!("DynoPill Settings"));
assert!(!win.is_null());
let mut pid=0;GetWindowThreadProcessId(win,&mut pid);
assert_eq!(pid,std::process::id());
PostMessageW(win,WM_CLOSE,0,0);
}
}

#[test]
#[ignore = "Opens a desktop Settings window"]
fn settings_helper_process(){
    let exe=std::env::current_exe().unwrap().parent().unwrap().parent().unwrap().join("dynopill.exe");
    let mut child=std::process::Command::new(exe).args(["--settings","0|1"]).spawn().unwrap();
    let mut win=null_mut();
    for _ in 0..40 {
        unsafe{ win=FindWindowW(null(),w!("DynoPill Settings")); }
        if !win.is_null(){break;}
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let mut pid=0;
    let found=!win.is_null();
    if found {
        unsafe{
            GetWindowThreadProcessId(win,&mut pid);
            PostMessageW(win,WM_CLOSE,0,0);
        }
    } else {
        let _=child.kill();
    }
    let status=child.wait().unwrap();
    assert!(found,"Settings window did not open");
    assert_ne!(pid,std::process::id(),"Settings ran in-process");
    assert!(status.success());
}

pub fn visible_accent()->u32{
let c=desktop::ACCENT.get();
let light=(c&255)*299+((c>>8)&255)*587+((c>>16)&255)*114;
if light<125000{0xD8D8D8}else{c}
}
