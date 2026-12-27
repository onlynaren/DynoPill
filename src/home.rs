thread_local! {static SCROLL:Cell<i32>=const{Cell::new(0)};}
thread_local! {static BT_SCROLL:Cell<usize>=const{Cell::new(0)};}
const COMPACT_CARDS: [i32; 4] = [15,165,315,465];

fn scroll_compact_bluetooth(x:i32,y:i32,step:isize)->bool{
    if !compact_home() || !(465..605).contains(&x) || !(81..131).contains(&y){return false}
    let (devices,_)=sysctrl::nearby_bluetooth();
    BT_SCROLL.set(BT_SCROLL.get().saturating_add_signed(step).min(devices.len().saturating_sub(2)));
    true
}

fn compact_home() -> bool {
    matches!(settings::order().as_str(),"01234"|"01243") &&
        [2,2,1,1,2].into_iter().enumerate().all(|(id,height)|
            settings::number(&format!("w{id}"),3,2,12)==3 &&
            settings::number(&format!("h{id}"),height,1,2)==height)
}
#[derive(Clone,Copy,Debug)]
struct Card{id:usize,x:i32,row:i32,width:i32,height:i32}
impl Card{
    fn top(self)->i32{52+(self.row-SCROLL.get())*71}
    fn bottom(self)->i32{self.top()+self.height*71-9}
    fn slider(self,x:i32)->i32{((x-self.x-10)*100/(self.width-20)).clamp(0,100)}
}
// First free rectangle in a twelve-column grid. Keep the WPF preview in sync.
fn cards()->Vec<Card>{
    let mut occupied=[0u32;12];
    let mut out=Vec::new();
    let mut seen=[false;5];
    let mut order=settings::order();
    if order=="01234"{order="01243".into();}
    for digit in order.bytes(){
        if !(b'0'..=b'4').contains(&digit){continue}
        let id=(digit-b'0') as usize;
        if std::mem::replace(&mut seen[id],true){continue}
        let w=settings::number(&format!("w{id}"),[3,3,3,3,3][id],2,12);
        let h=settings::number(&format!("h{id}"),[2,2,1,1,2][id],1,2);
        'scan:for row in 0..=10{
            for col in 0..=12-w{
                let mask=((1<<w)-1)<<col;
                let rows=&mut occupied[row..row+h as usize];
                if rows.iter().all(|r|r&mask==0){
                    for r in rows{*r|=mask}
                    out.push(Card{id,x:16+col*50,row:row as i32,width:w*50-9,height:h});
                    break 'scan
                }
            }
        }
    }
    let max=out.iter().map(|c|c.row+c.height).max().unwrap_or(2);
    SCROLL.set(SCROLL.get().min((max-2).max(0)));
    out
}
fn at(x:i32,y:i32)->Option<Card>{
    if !(52..185).contains(&y){return None}
    cards().into_iter().find(|c|x>=c.x&&x<c.x+c.width&&y>=c.top()&&y<c.bottom())
}
fn slider_value(id:usize,x:i32)->i32{
    if compact_home(){return ((x-325)*100/120).clamp(0,100)}
    cards().into_iter().find(|c|c.id==id).map_or(0,|c|c.slider(x))
}
unsafe fn click_home(h:HWND,x:i32,y:i32){
    if compact_home() {
        if !(54..131).contains(&y) {return}
        match x {
            15..155=>open_tab(Tab::Timer),
            217..278 if (102..126).contains(&y)=>desktop::media(61+((x-217)/20).min(2)),
            165..305=>desktop::media(60),
            325..341 if (82..99).contains(&y)=>{if let Some(m)=sysctrl::toggle_mute(){VOL_MUTED.set(m)}},
            325..=445 if (82..99).contains(&y)=>{
                let value=slider_value(2,x);
                sysctrl::set_volume(value);VOL_PCT.set(value);VOL_MUTED.set(false);
                SLIDER_DRAG.set(DragSlider::Volume);
            }
            325..=445 if (103..120).contains(&y)=>{
                sysctrl::set_brightness(slider_value(3,x),h);
                SLIDER_DRAG.set(DragSlider::Brightness);
            }
            549..599 if (61..81).contains(&y)=>{BT_SCROLL.set(0);sysctrl::discover_bluetooth(h)},
            471..599 if (81..121).contains(&y) && (y - 81) % 20 < 18 =>{
                let (devices,_)=sysctrl::nearby_bluetooth();
                let offset=BT_SCROLL.get().min(devices.len().saturating_sub(2));
                if let Some(device)=devices.into_iter().nth(offset+((y-81)/20) as usize){
                    sysctrl::pair_bluetooth(device,h);
                }
            }
            _=>{}
        }
        InvalidateRect(h,null(),0);
        return;
    }
    let Some(c)=at(x,y)else{return};
    let dy=y-(c.top()+c.bottom())/2;
    match c.id{
        0=>open_tab(Tab::Timer),
        1=>desktop::media(if dy<8{60}else{61+((x-c.x-c.width/2+45)/30).clamp(0,2)}),
        2|3 if (-9..=10).contains(&dy)=>{
            let v=c.slider(x);
            if c.id==2{sysctrl::set_volume(v);VOL_PCT.set(v);VOL_MUTED.set(false);SLIDER_DRAG.set(DragSlider::Volume)}
            else{sysctrl::set_brightness(v,h);SLIDER_DRAG.set(DragSlider::Brightness)}
        }
        2 if dy< -9=>{if let Some(m)=sysctrl::toggle_mute(){VOL_MUTED.set(m)}},
        2=>{
            if let Some(name)=sysctrl::cycle_audio_output(){
                toast(&format!("Output · {name}"));
            }else{
                open("ms-settings:sound");
            }
        }
        3=>open("ms-settings:display"),
        _ if dy>18 && x<c.x+35=>sysctrl::refresh_bt(h,true),
        _ if dy>18=>open("ms-settings:bluetooth"),
        _=>open("ms-settings:bluetooth"),
    }
    InvalidateRect(h,null(),0);
}
unsafe fn draw_home(dc:HDC,dpi:i32,aa:Option<&sysctrl::AaCanvas>,glass:&dyn Fn(i32,i32,i32,i32,f32),accent:u32,track:u32,white:u32){
    if compact_home(){
        draw_compact_home(dc,dpi,aa,glass);
        return;
    }
    let px=|n:i32|n*dpi/96;
    let saved=SaveDC(dc);
    IntersectClipRect(dc,0,px(52),px(620),px(185));
    let list=cards();
    let rows=list.iter().map(|c|c.row+c.height).max().unwrap_or(2);
    for c in list{
        let top=c.top();let bottom=c.bottom();
        if bottom<=52||top>=185{continue}
        let right=c.x+c.width;
        let mid=(top+bottom)/2;
        glass(c.x,top,right,bottom,10.0);
        let text=|s:&str,x:i32,w:i32,cy:i32,size:i32,color:u32,icon:bool|{
            let face=if icon{sysctrl::icon_font_name()}else{sysctrl::ui_font_name()};
            let face = wide(face);
            let font = if icon {
                sysctrl::ui_font(dpi, size, 400, &face)
            } else {
                sysctrl::menu_text_font(dpi, size, if color == 0xb8b6b4 { 400 } else { 600 }, &face)
            };
            let old=SelectObject(dc,font);
            SetTextColor(dc,color);
            let mut r=RECT{left:px(x),right:px(x+w),top:px(cy-size),bottom:px(cy+size)};
            DrawTextW(dc,wide(s).as_mut_ptr(),-1,&mut r,(if x==c.x+10 || x==c.x+26 || x==c.x+42{DT_LEFT}else{DT_CENTER})|DT_VCENTER|DT_SINGLELINE|DT_END_ELLIPSIS|DT_NOPREFIX);
            SelectObject(dc,old);DeleteObject(font);
        };
        let center=|s:&str,y:i32,size:i32,color:u32|text(s,c.x+5,c.width-10,mid+y,size,color,false);
        let dim=0xb8b6b4;
        let title=|s:&str|text(s,c.x+10,c.width-20,top+16,10,0xffffff,false);
        match c.id{
            0=>{
                let t=settings::time();
                let size=((c.width-10)*16/(t.chars().count().max(1) as i32*10)).clamp(11,25);
                center(&t,-10,size,0xffffff);
                center(&settings::date(),12,10,dim);
            }
            1=>{
                let s=desktop::track();
                let (name,artist)=s.split_once("   ·   ").unwrap_or((if s.is_empty(){"No media"}else{&s},""));
                if c.height>1{
                    title("Now Playing");
                    let artwork = desktop::draw_artwork(dc, RECT {
                        left: px(c.x+10), right: px(c.x+35),
                        top: px(top+35), bottom: px(top+60),
                    });
                    if let Some(a)=aa{
                        if !artwork {
                            a.fill_glass_rect(px(c.x+10) as f32,px(top+35) as f32,px(25) as f32,px(25) as f32,5.,0xffffbc74,0xff95164c,None);
                        }
                        let (pos,len,_) =desktop::playback();
                        let bar=|w:i32,color|a.fill_round_rect(px(c.x+10) as f32,px(top+73) as f32,px(w) as f32,px(3) as f32,2.,color);
                        bar(c.width-20,track);
                        if len>0{
                            bar(((c.width-20) as i64*pos.min(len)/len) as i32,white);
                            let stamp=|v:i64|format!("{}:{:02}",v/60,v%60);
                            text(&stamp(pos),c.x+10,34,top+86,8,dim,false);
                            text(&format!("-{}",stamp((len-pos).max(0))),right-43,34,top+86,8,dim,false);
                        }
                    }
                    if !artwork {
                        text("\u{E8D6}",c.x+11,23,top+47,13,0xffffff,true);
                    }
                    text(name,c.x+42,c.width-47,top+42,10,0xffffff,false);
                    text(artist,c.x+42,c.width-47,top+54,9,dim,false);
                }else{title(name)}
                for(i,glyph) in ["\u{E892}",if desktop::playback().2{"\u{E769}"}else{"\u{E768}"},"\u{E893}"].iter().enumerate(){
                    text(glyph,c.x+c.width/2-15+(i as i32-1)*30,30,bottom-21,15,0xffffff,true);
                }
            }
            2|3=>{
                let volume=c.id==2;
                let pct=if volume{VOL_PCT.get()}else{sysctrl::brightness_cached()};
                let name=if !volume{"Brightness"}else if VOL_MUTED.get(){"Muted"}else{"Volume"};
                text(if volume{"\u{E767}"}else{"\u{E706}"},c.x+10,15,mid-15,11,0xffffff,true);
                text(name,c.x+26,c.width-28,mid-15,10,0xffffff,false);
                draw_aa_slider(aa,px(c.x+10) as f32,px(mid-1) as f32,px(c.width-20) as f32,px(7) as f32,pct,track,white,white);
                text(&format!("{}% · {}",pct,if volume{"Output"}else{"Display"}),c.x+10,c.width-14,mid+16,9,dim,false);
            }
            _=>{
                text("\u{E702}",c.x+10,14,top+16,11,bgr(119, 181, 255),true);
                text("Bluetooth",c.x+26,c.width-29,top+16,10,0xffffff,false);
                let bt=sysctrl::bt_devices();
                text(bt.first().map(String::as_str).unwrap_or("No devices"),c.x+10,c.width-20,top+38,10,0xffffff,false);
                if c.height>1{
                    if let Some(a)=aa{a.hline(px(c.x+10) as f32,px(right-10) as f32,px(top+60) as f32,1.,0x24ffffff);}
                    if let Some(second)=bt.get(1){text(second,c.x+10,c.width-20,top+73,9,dim,false);}
                    if let Some(a)=aa{
                        a.fill_round_rect(px(c.x+10) as f32,px(bottom-30) as f32,px(22) as f32,px(22) as f32,px(11) as f32,0x18ffffff);
                        a.fill_round_rect(px(c.x+38) as f32,px(bottom-30) as f32,px(22) as f32,px(22) as f32,px(11) as f32,0x18ffffff);
                    }
                    let icon_f = sysctrl::ui_font(dpi, 10, 400, &wide(sysctrl::icon_font_name()));
                    let oi = SelectObject(dc, icon_f);
                    SetTextColor(dc, 0xffffff);
                    let mut r1 = RECT { left: px(c.x+10), right: px(c.x+32), top: px(bottom-30), bottom: px(bottom-8) };
                    DrawTextW(dc, wide("\u{E72C}").as_mut_ptr(), -1, &mut r1, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                    SetTextColor(dc, bgr(119,181,255));
                    let mut r2 = RECT { left: px(c.x+38), right: px(c.x+60), top: px(bottom-30), bottom: px(bottom-8) };
                    DrawTextW(dc, wide("\u{E702}").as_mut_ptr(), -1, &mut r2, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                    SelectObject(dc, oi);
                    DeleteObject(icon_f);
                }
            }
        }
    }
    if rows>2&&let Some(a)=aa{
        a.fill_round_rect(px(610) as f32,px(52+133*SCROLL.get()/rows) as f32,px(3) as f32,px(266/rows) as f32,1.0,accent);
    }
    RestoreDC(dc,saved);
}

unsafe fn draw_compact_home(dc:HDC,dpi:i32,aa:Option<&sysctrl::AaCanvas>,glass:&dyn Fn(i32,i32,i32,i32,f32)){
    let px=|v:i32|v*dpi/96;
    let paint=|value:&str,x:i32,y:i32,w:i32,h:i32,size:i32,color:u32,flags:u32,icon:bool|{
        let face=wide(if icon{sysctrl::icon_font_name()}else{sysctrl::ui_font_name()});
        let font=if icon{sysctrl::ui_font(dpi,size,400,&face)}
            else{sysctrl::menu_text_font(dpi,size,if size>=10{600}else{400},&face)};
        let old=SelectObject(dc,font);
        SetTextColor(dc,color);
        let mut rect=RECT{left:px(x),top:px(y),right:px(x+w),bottom:px(y+h)};
        DrawTextW(dc,wide(value).as_mut_ptr(),-1,&mut rect,
            flags|DT_VCENTER|DT_SINGLELINE|DT_END_ELLIPSIS|DT_NOPREFIX);
        SelectObject(dc,old);DeleteObject(font);
    };
    let fill=|x,y,w,h,r,color|if let Some(a)=aa{
        let f=|v:i32|v as f32*dpi as f32/96.;
        a.fill_round_rect(f(x),f(y),f(w),f(h),f(r),color);
    };
    let foreground=0xffffff;
    let muted=bgr(170,170,178);
    let connected_fg=bgr(100,224,157);
    for (x,title) in COMPACT_CARDS.into_iter().zip(["Clock","Now Playing","Controls","Bluetooth"]){
        glass(x,54,x+140,131,11.);
        paint(title,x+10,62,120,16,10,foreground,DT_LEFT,false);
    }
    paint(&settings::time(),23,80,124,29,20,foreground,DT_CENTER,false);
    paint(&settings::date(),23,109,124,15,9,muted,DT_CENTER,false);
    fill(175,83,37,37,7,0xff26262a);
    if !desktop::draw_artwork(dc,RECT{left:px(175),top:px(83),right:px(212),bottom:px(120)}){
        paint("\u{E8D6}",175,83,37,37,17,muted,DT_CENTER,true);
    }
    let title=desktop::track();
    let (name,artist)=title.split_once("   ·   ").unwrap_or((title.as_str(),""));
    paint(if name.is_empty(){"Nothing playing"}else{name},218,80,80,14,9,foreground,DT_LEFT,false);
    paint(artist,218,94,80,12,8,muted,DT_LEFT,false);
    for (i,glyph) in ["\u{E892}",if desktop::playback().2{"\u{E769}"}else{"\u{E768}"},"\u{E893}"].into_iter().enumerate(){
        paint(glyph,217+i as i32*20,103,20,20,11,foreground,DT_CENTER,true);
    }
    for (y,value,glyph) in [
        (82,VOL_PCT.get(),if VOL_MUTED.get(){"\u{E74F}"}else{"\u{E767}"}),
        (104,sysctrl::brightness_cached(),"\u{E706}"),
    ]{
        fill(325,y,120,16,8,0xff333338);
        let width=120*value.clamp(0,100)/100;
        if width>0{fill(325,y,width,16,8,0xfff5f5f7);}
        paint(glyph,327,y,14,16,9,if width>=16{bgr(29,29,32)}else{foreground},DT_CENTER,true);
    }
    let (devices,hint)=sysctrl::nearby_bluetooth();
    fill(549,62,49,17,8,0x28ffffff);
    paint("Refresh",549,62,49,17,8,foreground,DT_CENTER,false);
    if devices.is_empty(){
        paint(hint,476,91,118,18,9,muted,DT_LEFT,false);
    }
    let offset=BT_SCROLL.get().min(devices.len().saturating_sub(2));
    for (index,name) in devices.iter().skip(offset).take(2).enumerate(){
        let y=81+index as i32*20;
        fill(472,y,126,18,6,if name.connected{0x2464e09d}else{0x16ffffff});
        paint("\u{E702}",475,y,14,18,9,if name.connected{connected_fg}else{muted},DT_CENTER,true);
        paint(&name.name,490,y,57,18,9,foreground,DT_LEFT,false);
        let (action,color)=if name.connected{("Disconnect",connected_fg)}
            else if name.paired{("Connect",bgr(167,209,255))}
            else{("Pair",bgr(167,209,255))};
        paint(action,550,y,44,18,8,color,DT_RIGHT,false);
    }
    if !devices.is_empty() && hint!="Select a device" {
        paint(hint,476,120,118,11,8,muted,DT_LEFT,false);
    } else if devices.len()>2 {
        paint(&format!("{}–{} of {} · Scroll",offset+1,(offset+2).min(devices.len()),devices.len()),
            476,120,118,11,8,muted,DT_LEFT,false);
    }
}
#[test]fn grid_matches_defaults(){
    assert_eq!(cards().len(),5);
    assert_eq!(at(390,90).unwrap().id,2);
    assert_eq!(at(390,150).unwrap().id,3);
    assert_eq!(at(575,100).unwrap().id,4);
    assert!(at(5,20).is_none());
}
