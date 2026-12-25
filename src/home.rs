thread_local! {static SCROLL:Cell<i32>=const{Cell::new(0)};}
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
    cards().into_iter().find(|c|c.id==id).map_or(0,|c|c.slider(x))
}
unsafe fn click_home(h:HWND,x:i32,y:i32){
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
#[test]fn grid_matches_defaults(){
    assert_eq!(cards().len(),5);
    assert_eq!(at(390,90).unwrap().id,2);
    assert_eq!(at(390,150).unwrap().id,3);
    assert_eq!(at(575,100).unwrap().id,4);
    assert!(at(5,20).is_none());
}
