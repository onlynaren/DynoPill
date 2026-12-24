using System;
using System.Collections.Generic;
using System.Linq;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Markup;
using System.Windows.Threading;
using System.Windows.Automation;
using System.Runtime.InteropServices;
using System.IO;
using Microsoft.Win32;
using System.Reflection;
using System.Globalization;

public class DynoPillSettings:Window{
    [DllImport("user32.dll")] static extern bool PostMessage(IntPtr h,int msg,IntPtr a,IntPtr b);
    [DllImport("dwmapi.dll")] static extern int DwmSetWindowAttribute(IntPtr h,int attr,ref int value,int len);
    static string path=Path.Combine(DataDirectory(),"appearance.ini");
    static string DataDirectory(){
        var local=Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
        var current=Path.Combine(local,"DynoPill");
        var legacy=Path.Combine(local,"OpenIsland");
        return !Directory.Exists(current)&&Directory.Exists(legacy)?legacy:current;
    }
    static IntPtr host;
    static int monitors=1;
    static bool test;
    const string blue="#D8D8D8",white="#F5F6FA",muted="#AAAFBB",soft="#1A1A1D",startup=@"Software\Microsoft\Windows\CurrentVersion\Run";
    Dictionary<string,string> values=new Dictionary<string,string>();
    StackPanel main=new StackPanel(), navigation=new StackPanel();
    ScrollViewer scroll=new ScrollViewer();
    TextBlock saved=Text("Saved locally",12,muted),clock,caption;
    Border pill;
    Grid preview;
    string[] names={"General","Appearance","Features","Behaviour","Home","User Guide"};
    string[] icons={"\uE713","\uE790","\uE8FD","\uE962","\uE80F","\uE897"};
    Button[] tabs;
    int page;
    DispatcherTimer debounce=new DispatcherTimer(),ticker=new DispatcherTimer();
    bool dirty;
    static Brush Paint(string c){return (Brush)new BrushConverter().ConvertFromString(c);}
    static TextBlock Text(string s,double size=14,string color=white,bool bold=false){
        return new TextBlock{Text=s,FontSize=size,Foreground=Paint(color),FontWeight=bold?FontWeights.SemiBold:FontWeights.Normal,VerticalAlignment=VerticalAlignment.Center,TextWrapping=TextWrapping.Wrap};
    }
    new static TextBlock Icon(string glyph,int size=17,string color=white){
        var t=Text(glyph,size,color);t.FontFamily=new FontFamily("Segoe MDL2 Assets");return t;
    }
    static StackPanel Row(){return new StackPanel{Orientation=Orientation.Horizontal,VerticalAlignment=VerticalAlignment.Center};}
    static Button Btn(object label,Action click,string bg="#303137"){
        var b=new Button{Content=label,Background=Paint(bg),HorizontalContentAlignment=HorizontalAlignment.Center,VerticalAlignment=VerticalAlignment.Center};
        b.Click+=(o,e)=>click();return b;
    }
    static Border Box(UIElement child,string color=soft,int pad=16,int radius=14){
        return new Border{Background=Paint(color),CornerRadius=new CornerRadius(radius),Padding=new Thickness(pad),Child=child};
    }
    static void Add(Panel p,UIElement e){p.Children.Add(e);}
    static void Docked(DockPanel p,UIElement e,Dock side){DockPanel.SetDock(e,side);Add(p,e);}
    string Get(string k,string d){string v;return values.TryGetValue(k,out v)?v:d;}
    int N(string k,int d){int n;return int.TryParse(Get(k,""),out n)?n:d;}
    void Set(string k,object v){
        values[k]=v.ToString();dirty=true;saved.Text="Applying…";debounce.Stop();debounce.Start();UpdatePreview();
    }
    void Flush(){
        debounce.Stop();if(!dirty)return;
        try{
            Directory.CreateDirectory(Path.GetDirectoryName(path));
            var temp=path+"."+Guid.NewGuid().ToString("N");
            File.WriteAllLines(temp,values.Select(x=>x.Key+"="+x.Value),new System.Text.UTF8Encoding(false));
            if(File.Exists(path))File.Replace(temp,path,null);else File.Move(temp,path);
            bool sent=host!=IntPtr.Zero&&PostMessage(host,0x8000+81,IntPtr.Zero,IntPtr.Zero);
            saved.Text=sent?"Saved locally":"Saved for next launch";dirty=false;
        }catch(IOException){saved.Text="Save failed";}catch(UnauthorizedAccessException){saved.Text="Cannot write settings.";}
    }
    void Heading(string label,string note=""){
        var t=Text(label,18,white,true);t.Margin=new Thickness(0,23,0,9);Add(main,t);
        if(note!="")Add(main,Text(note,13,muted));
    }
    void Setting(string title,FrameworkElement control,string note=""){
        var d=new DockPanel{MinHeight=50,Margin=new Thickness(0,1,0,1)};
        control.VerticalAlignment=VerticalAlignment.Center;
        AutomationProperties.SetName(control,title);Docked(d,control,Dock.Right);
        var label=new StackPanel{VerticalAlignment=VerticalAlignment.Center,Margin=new Thickness(0,6,14,6)};
        Add(label,Text(title));if(note!="")Add(label,Text(note,12,muted));
        Add(d,label);Add(main,d);
    }
    void Switch(string k,string label,bool def,string note=""){
        var box=new CheckBox{IsChecked=N(k,def?1:0)==1};
        box.Click+=(o,e)=>Set(k,box.IsChecked==true?1:0);Setting(label,box,note);
    }
    void Choice(string k,string label,int def,params string[] options){
        var box=new ComboBox{Width=262,ItemsSource=options,SelectedIndex=Math.Max(0,Math.Min(options.Length-1,N(k,def)))};
        box.SelectionChanged+=(o,e)=>Set(k,box.SelectedIndex);Setting(label,box);
    }
    void Range(string k,string title,int lo,int hi,int step,int def,string unit,string note=""){
        var r=Row();
        var s=new Slider{Minimum=lo,Maximum=hi,TickFrequency=step,SmallChange=step,LargeChange=step,IsSnapToTickEnabled=true,IsMoveToPointEnabled=true,Width=208,Value=N(k,def)};
        AutomationProperties.SetName(s,title);
        Func<string> value=()=>unit=="×"?(s.Value/100).ToString("0.00")+unit:s.Value.ToString("0")+unit;
        var t=Text(value(),13);t.Width=64;t.TextAlignment=TextAlignment.Right;
        s.ValueChanged+=(o,e)=>{t.Text=value();Set(k,(int)s.Value);};Add(r,s);Add(r,t);Setting(title,r,note);
    }
    void ColorRow(string k,string title,string def){
        var r=Row();var swatch=Box(null,Get(k,def),0,13);swatch.Width=swatch.Height=26;Add(r,swatch);
        var hex=new TextBox{Text=Get(k,def),MaxLength=7,Width=86,Padding=new Thickness(5),Margin=new Thickness(8,0,6,0),Background=Paint("#303137"),Foreground=Paint(white),CaretBrush=Paint(white),BorderThickness=new Thickness(0),FontSize=13};
        AutomationProperties.SetName(hex,title+" hex");Add(r,hex);
        hex.TextChanged+=(o,e)=>{if(System.Text.RegularExpressions.Regex.IsMatch(hex.Text,"^#[a-fA-F0-9]{6}$")){swatch.Background=Paint(hex.Text);Set(k,hex.Text);} };
        hex.LostFocus+=(o,e)=>hex.Text=Get(k,def);
        foreach(var c in new[]{"#FFFFFF","#D8D8D8","#8E8E93","#3A3A3C","#1687FF","#39D996","#FFAC35","#000000"}){
            var dot=Box(null,c,0,10);dot.Width=dot.Height=17;
            var b=Btn(dot,()=>hex.Text=c,"Transparent");b.Padding=new Thickness(1);b.ToolTip=c;AutomationProperties.SetName(b,c);Add(r,b);
        }
        Setting(title,r);
    }
    void Hero(){
        var d=new DockPanel();clock=Text("",16,white,true);clock.HorizontalAlignment=HorizontalAlignment.Center;
        pill=Box(clock,"#000000",0,20);pill.Width=155;pill.Height=39;
        Docked(d,pill,Dock.Right);
        var s=new StackPanel();Add(s,Text("Live preview",14,white,true));caption=Text("",13,"#C3CFDF");Add(s,caption);Add(d,s);
        var card=Box(d);card.Background=new LinearGradientBrush(Color.FromRgb(22,22,25),Color.FromRgb(11,11,14),15);
        Add(main,card);UpdatePreview();
    }
    static readonly string[] fontChoices={
        "Automatic","Segoe UI","Arial","Bahnschrift","Tahoma","Consolas",
        "Times New Roman","Georgia","Verdana","Calibri",
        "Basteleur","Hepta Slab","Gelasio","Sligoil Micro","Familjen Grotesk"
    };
    static bool IsBundledFont(int i){return i>=10&&i<=14;}
    FontFamily PreviewFont(string key,string automatic){
        var i=Math.Max(0,Math.Min(fontChoices.Length-1,N(key,0)));
        if(i==0)return new FontFamily(automatic);
        if(IsBundledFont(i)){
            var folder=Path.GetDirectoryName(typeof(DynoPillSettings).Assembly.Location);
            if(!String.IsNullOrEmpty(folder)){
                var name=i==13?"Sligoil":fontChoices[i];
                return new FontFamily(new Uri(folder+Path.DirectorySeparatorChar),"./fonts/#"+name);
            }
        }
        return new FontFamily(fontChoices[i]);
    }
    static readonly string[] fontWeights={"Light","Standard","Medium","Bold"};
    FontWeight PreviewWeight(string key,int normal){
        var index=Math.Max(0,Math.Min(3,N(key,1)));
        return FontWeight.FromOpenTypeWeight(Math.Max(300,Math.Min(800,normal+(index-1)*100)));
    }
    void UpdatePreview(){
        if(clock==null)return;
        var now=DateTime.Now;
        bool twelve=N("format",0)==1||(N("format",0)==0&&CultureInfo.CurrentCulture.DateTimeFormat.ShortTimePattern.Contains("h"));
        var fmt=(twelve?"h:mm":"HH:mm")+(N("seconds",0)==1?":ss":"")+(twelve&&N("ampm",1)==1?" tt":"");
        var date=new[]{"","ddd d MMM","d MMM yyyy","ddd, MMM d"}[Math.Max(0,Math.Min(3,N("date",1)))];
        clock.FontFamily=PreviewFont("notch_font","SF Pro Display, SF Pro, Segoe UI Variable Display, Segoe UI");
        caption.FontFamily=PreviewFont("menu_font","SF Pro Text, SF Pro, Segoe UI Variable Text, Segoe UI");
        clock.FontSize=16*Math.Max(85,Math.Min(130,N("notch_font_size",100)))/100.0;
        clock.FontWeight=PreviewWeight("notch_font_weight",400);
        caption.FontSize=13*Math.Max(85,Math.Min(115,N("menu_font_size",100)))/100.0;
        caption.FontWeight=PreviewWeight("menu_font_weight",400);
        pill.Width=155*Math.Max(80,Math.Min(150,N("notch_width",100)))/100.0;
        clock.Text=now.ToString(fmt);caption.Text=(date==""?"":now.ToString(date)+"   ")+clock.Text;
        pill.Background=Paint(Get("background","#000000"));pill.Opacity=Math.Max(.45,Math.Min(1,N("opacity",100)/100.0));
        var c=((SolidColorBrush)pill.Background).Color;
        clock.Foreground=Paint(c.R*.299+c.G*.587+c.B*.114>150?"#13151A":white);
        pill.BorderBrush=Paint(Get("accent",blue));pill.BorderThickness=new Thickness(Math.Max(0,N("rim",35))/50.0);
    }
    void General(){
        Hero();Heading("Startup");
        var launch=new CheckBox{IsChecked=!test&&Registry.GetValue(@"HKEY_CURRENT_USER\"+startup,"DynoPill",null)!=null};
        launch.Click+=(o,e)=>{
            try{using(var key=Registry.CurrentUser.CreateSubKey(startup)){
                if(launch.IsChecked==true){
                    using(var process=System.Diagnostics.Process.GetCurrentProcess()){
                        key.SetValue("DynoPill","\""+process.MainModule.FileName+"\"");
                    }
                }else key.DeleteValue("DynoPill",false);
            }saved.Text="Saved locally";}catch(Exception){launch.IsChecked=!launch.IsChecked;saved.Text="Startup change failed";}
        };
        Setting("Start DynoPill with Windows",launch);
        Switch("tray","Show tray icon",true,"Reopen settings from the gear or shortcut.");
        Heading("Placement");
        Choice("screen","Monitor",0,Enumerable.Range(1,monitors).Select(i=>"Display "+i+(i==1?"  ·  Primary":"")).ToArray());
        Choice("position","Position",1,"Left","Centre","Right");
        Range("scale","Island size",85,150,5,100,"%");
        Range("gap","Distance from top",0,48,1,8," px");
        Heading("Shortcuts");
        Setting("Open dashboard",Text("Control   +   Alt   +   I",14,muted));
        Setting("Privacy mode",Text("Control   +   Alt   +   P",14,muted));
        Setting("Open settings",Text("Control   +   Alt   +   ,",14,muted));
    }
    void Appearance(){
        Hero();Heading("Clock and date");
        Switch("header","Show time in the open notch",true);
        Choice("format","Time format",0,"Same as Windows","12-hour","24-hour");
        Switch("seconds","Show seconds",false);Switch("ampm","Show morning or afternoon indicator",true,"Applies to the 12-hour clock.");
        Choice("date","Date",1,"Hidden","Day and date (Sat 4 Oct)","Date and year (4 Oct 2025)","Month first (Sat, Oct 4)");
        Heading("Notch typography and width");
        Choice("notch_font","Notch font",0,fontChoices);
        Range("notch_font_size","Notch font size",85,130,5,100,"%");
        Choice("notch_font_weight","Notch font weight",1,fontWeights);
        Range("notch_width","Notch width",80,150,5,100,"%");
        Heading("Menu typography and width");
        Choice("menu_font","Menu font",0,fontChoices);
        Range("menu_font_size","Menu font size",85,115,5,100,"%");
        Choice("menu_font_weight","Menu font weight",1,fontWeights);
        Range("menu_width","Menu width",85,125,5,100,"%","Scales the expanded menu and its controls.");
        Heading("Colours and background");
        ColorRow("accent","Accent colour",blue);ColorRow("background","Background colour","#000000");
        Range("opacity","Clock opacity",45,100,1,100,"%");
        Choice("finish","Card surface",1,"Solid","Soft gradient","Tinted glass");
        Range("tint","Accent tint",0,100,1,38,"%","Used for tinted glass cards.");
        Range("rim","Sheen and rim highlight",0,100,1,35,"%");
        Heading("Motion");Switch("motion","Animations",true);
        Range("speed","Animation speed",50,200,5,100,"×");
    }
    void Features(){
        Heading("File shelf");Switch("drops","Reveal drop targets",true,"Drag toward the clock to open the shelf and converter.");
        Switch("persist","Remember shelf files",true,"Keeps local paths and pins between sessions. Turning this off clears saved paths and pins.");
        Heading("Clipboard");Switch("indicator","Show capture indicator",true,"The dot appears while clipboard capture is active.");
        Range("expiry","History lifetime",1,2880,1,2880," minutes","Pinned clipboard items expire too. 2880 minutes = 2 days.");
        Heading("Dashboard");Switch("battery","Show battery in the header",true);
        Switch("alerts","Show dashboard notifications",true);
        Switch("media_pill","Show media timing in the collapsed pill",true,"Turn this off to keep media information in the Home dashboard.");
        Heading("Privacy");
        Switch("privacy_on_lock","Enter Privacy Mode when Windows locks",true,"When enabled, locking Windows pauses clipboard capture and clears in-memory clipboard and Shelf items. Use Ctrl + Alt + P after unlocking to resume.");
        Add(main,Text("Use Ctrl + Alt + P to toggle Privacy Mode manually.",14,muted));
    }
    void Behaviour(){
        Heading("Pointer");Switch("hover","Open on hover",true);
        Range("delay","Hover delay",100,1500,10,180," milliseconds");
        Range("leave","Collapse delay",100,2000,50,250," milliseconds","Pinned dashboards stay open.");
        Heading("Visibility");Switch("fullscreen","Hide during fullscreen apps",true);
        Heading("Interaction");Add(main,Text("Press Ctrl + Space to temporarily dim the clock and disable hover and drop targets. Press it again to restore them.",14,muted));
    }
    string[] cards={"Clock","Now Playing","Volume","Brightness","Bluetooth"};
    string[] hints={"Time and date","Track and playback","Mute and output","Display level","Paired devices"};
    string[] glyphs={"\uE917","\uE8D6","\uE767","\uE706","\uE702"};
    int[] widths={3,3,3,3,3}, heights={2,2,1,1,2};
    int W(int i){return Math.Max(2,Math.Min(12,N("w"+i,widths[i])));}
    int H(int i){return N("h"+i,heights[i])==1?1:2;}
    List<int> Order(){return Get("order","01243").Where(c=>c>='0'&&c<='4').Select(c=>c-'0').Distinct().ToList();}
    void Change(List<int> order){Set("order",String.Concat(order.Select(i=>i.ToString())));Page(4,true);}
    Button Small(string glyph,string tip,Action a,bool enabled=true){
        var b=Btn(Icon(glyph,12),a,"Transparent");b.Padding=new Thickness(6,8,6,8);b.ToolTip=tip;b.IsEnabled=enabled;AutomationProperties.SetName(b,tip);return b;
    }
    void Home(){
        var d=new DockPanel();Docked(d,Btn("Reset layout",()=>{
            for(int i=0;i<5;i++){values.Remove("w"+i);values.Remove("h"+i);}
            Change(new List<int>{0,1,2,4,3});}),Dock.Right);
        Add(d,Text("Arrange cards on a 12-column grid. Scroll in Home for extra rows.",13,muted));Add(main,d);
        Heading("Preview");preview=new Grid();
        for(int i=0;i<12;i++)preview.ColumnDefinitions.Add(new ColumnDefinition());
        var order=Order();var used=new bool[12,12];
        foreach(var i in order){
            int col=0,row=0;
            for(int j=0;j<132;j++){
                row=j/12;col=j%12;
                if(col+W(i)>12)continue;
                bool ok=true;for(int a=col;a<col+W(i);a++)for(int b=row;b<row+H(i);b++)if(used[a,b])ok=false;
                if(ok)break;
            }
            for(int a=col;a<col+W(i);a++)for(int b=row;b<row+H(i);b++)used[a,b]=true;
            while(preview.RowDefinitions.Count<row+H(i))preview.RowDefinitions.Add(new RowDefinition{Height=new GridLength(48)});
            var t=Text(cards[i],12,white,true);t.HorizontalAlignment=HorizontalAlignment.Center;
            var card=Box(t,i==0?"#2C2C30":"#1E1E22",2,9);card.Margin=new Thickness(3);
            Grid.SetRow(card,row);Grid.SetColumn(card,col);Grid.SetRowSpan(card,H(i));Grid.SetColumnSpan(card,W(i));Add(preview,card);
        }
        Add(main,Box(preview,"#090A0D",8));Heading("On Home  ·  "+order.Count);
        foreach(var i in order){
            int j=order.IndexOf(i);var line=new DockPanel();var actions=Row();
            foreach(var key in new[]{"w","h"}){
                bool width=key=="w";int val=width?W(i):H(i);string label=width?"Width":"Height";
                Add(actions,Small("\uE738","Reduce "+label,()=>{Set(key+i,val-1);Page(4,true);},val>(width?2:1)));
                var v=Text(label+" "+val,12);v.TextAlignment=TextAlignment.Center;v.Width=58;Add(actions,v);
                Add(actions,Small("\uE710","Increase "+label,()=>{Set(key+i,val+1);Page(4,true);},val<(width?12:2)));
            }
            Add(actions,Small("\uE70E","Move up",()=>{order.RemoveAt(j);order.Insert(j-1,i);Change(order);},j>0));
            Add(actions,Small("\uE70D","Move down",()=>{order.RemoveAt(j);order.Insert(j+1,i);Change(order);},j<order.Count-1));
            Add(actions,Small("\uE74D","Remove "+cards[i],()=>{order.Remove(i);Change(order);},order.Count>1));
            Docked(line,actions,Dock.Right);var icon=Icon(glyphs[i],18,"#D8D8DC");icon.Margin=new Thickness(0,0,14,0);Docked(line,icon,Dock.Left);
            var s=new StackPanel();Add(s,Text(cards[i],14,white,true));Add(s,Text(hints[i],12,muted));Add(line,s);
            var box=Box(line,soft,13);box.Margin=new Thickness(0,0,0,7);Add(main,box);
        }
        foreach(int i in Enumerable.Range(0,5).Except(order))Setting(cards[i],Btn("+ Add card",()=>{order.Add(i);Change(order);}));
    }
    Border GuideCard(string title,string detail,string[] keys,bool featured){
        var content=new StackPanel();
        var label=Text(title,featured?17:14,white,true);
        Add(content,label);
        var body=Text(detail,14,"#C8CAD2");
        body.Margin=new Thickness(0,6,0,0);
        Add(content,body);
        if(keys.Length>0){
            var shortcut=new WrapPanel{Margin=new Thickness(0,10,0,0)};
            foreach(var key in keys){
                var cap=Box(Text(key,12,white,true),"#343641",0,5);
                cap.Padding=new Thickness(7,3,7,3);
                cap.Margin=new Thickness(0,0,5,3);
                Add(shortcut,cap);
            }
            Add(content,shortcut);
        }
        var card=Box(content,featured?"#202B3D":"#1D1E23",14,12);
        card.BorderBrush=Paint(featured?"#42597B":"#303139");
        card.BorderThickness=new Thickness(1);
        return card;
    }
    void GuideTip(string title,string detail,params string[] keys){
        var card=GuideCard(title,detail,keys,false);
        card.Margin=new Thickness(0,0,0,7);
        Add(main,card);
    }
    void Guide(){
        Heading("Start here");
        var essentials=new System.Windows.Controls.Primitives.UniformGrid{Columns=3};
        var cards=new[]{
            GuideCard("Open DynoPill","Hover over the clock or use the shortcut below. Press Esc to close.",new[]{"Ctrl","Alt","I"},true),
            GuideCard("Preview a screenshot","In Clipboard, hover over a screenshot under Copied. Press Space to open or close it.",new[]{"Space"},true),
            GuideCard("Save a file","Drag a file toward the clock and drop it on Clipboard / Shelf.",new string[0],true)
        };
        for(int i=0;i<cards.Length;i++){
            cards[i].Margin=new Thickness(0,0,i==cards.Length-1?0:8,0);
            Add(essentials,cards[i]);
        }
        Add(main,essentials);
        Heading("Clipboard and Shelf");
        GuideTip("Copy an item again","Click a text or image entry under Copied. Paste it wherever you need it.");
        GuideTip("Find an item","Click Search Clipboard and Shelf and type part of the text or file name. Click Reset to show everything again.");
        GuideTip("Open or attach a file","Click a Shelf tile to open it. Drag it into an app’s file drop area and look for the Windows copy cursor. If the drop fails, right-click the tile and choose Copy file.");
        GuideTip("Pin or locate an item","Right-click a Clipboard or Shelf item and choose Pin to top. Shelf pins survive a restart when Remember shelf files is on. Right-click a Shelf file and choose Open in Explorer to locate it.");
        GuideTip("Undo a removal","Use Undo removal to restore items from the last delete or clear, while those items are still available.","Ctrl","Z");
        GuideTip("Manage your items","Scroll over Copied or Shelf for more items. Use X to remove one, or use the capture control above Copied to pause clipboard capture.");
        Heading("Documents and Timer");
        GuideTip("Convert a file","Drag a file toward the clock and hover over Doc Converter. Release on a format to save beside the original, or hover over Back to return to the drop choices.");
        GuideTip("Open Document Studio","Use the shortcut to open the document workspace.","Ctrl","Alt","O");
        GuideTip("Set your own timer","In Timer, click the minutes, type a duration, and press Enter or click Start Custom. You can also use + and −.");
        GuideTip("Name a timer","Type in Timer name before starting a preset or custom timer. The name appears on the countdown and in its completion alert.");
        Heading("Dashboard shortcuts");
        GuideTip("Keep the dashboard open","Click the pin in the dashboard header. Click it again to let the dashboard collapse when you move away.");
        GuideTip("Open Settings","Click the gear, use the tray menu, or use the shortcut.","Ctrl","Alt",",");
        GuideTip("Click through the clock","This shortcut dims the clock and pauses hover and drop targets. Press it again to restore them. If Ctrl + Space is in use, try Ctrl + Alt + Space.","Ctrl","Space");
        Heading("Privacy");
        GuideTip("Pause and clear with Privacy Mode","This pauses clipboard capture and clears in-memory Clipboard and Shelf items. Press the shortcut again to resume.","Ctrl","Alt","P");
        GuideTip("Pause clipboard capture temporarily","In Clipboard, click the small timer icon beside On and choose a duration. The countdown shows when capture resumes. Click Resume to end the pause early.");
        GuideTip("Enter Privacy Mode when Windows locks","Turn on the matching switch under Features. After unlocking, use the Privacy Mode shortcut to resume.");
    }
    void Page(int i,bool keep=false){
        page=i;clock=null;main.Children.Clear();
        for(int j=0;j<tabs.Length;j++){
            tabs[j].Background=Paint(i==j?"#242428":"Transparent");
            foreach(TextBlock t in ((Panel)tabs[j].Content).Children)t.Foreground=Paint(i==j?"#FFFFFF":"#B8BAC2");
        }
        var title=Text(names[i],29,white,true);title.Margin=new Thickness(0,0,0,20);Add(main,title);
        switch(i){case 0:General();break;case 1:Appearance();break;case 2:Features();break;case 3:Behaviour();break;case 4:Home();break;case 5:Guide();break;}
        if(!keep)scroll.ScrollToTop();
    }
    DynoPillSettings(string[] args){
        tabs=new Button[names.Length];
        if(File.Exists(path))foreach(var l in File.ReadAllLines(path)){
            int p=l.IndexOf('=');if(p>0)values[l.Substring(0,p)]=l.Substring(p+1);
        }
        foreach(string a in args.Skip(2)){var item=a.Split('=');if(item.Length==2&&!values.ContainsKey(item[0]))values[item[0]]=item[1];}
        Title="DynoPill Settings";Width=Math.Min(1060,SystemParameters.WorkArea.Width*.95);Height=Math.Min(786,SystemParameters.WorkArea.Height*.91);
        using(var stream=Assembly.GetExecutingAssembly().GetManifestResourceStream("app-icon")){
            base.Icon=System.Windows.Media.Imaging.BitmapFrame.Create(stream,
                System.Windows.Media.Imaging.BitmapCreateOptions.None,
                System.Windows.Media.Imaging.BitmapCacheOption.OnLoad);
        }
        MinWidth=840;MinHeight=500;WindowStartupLocation=WindowStartupLocation.CenterScreen;Background=Paint("#141519");FontFamily=new FontFamily("SF Pro Text, SF Pro, Segoe UI Variable Text, Segoe UI");FontSize=14;
        TextOptions.SetTextFormattingMode(this,TextFormattingMode.Display);
        SourceInitialized+=(o,e)=>{int on=1;DwmSetWindowAttribute(new WindowInteropHelper(this).Handle,20,ref on,4);};
        var root=new DockPanel();Content=root;
        var side=new DockPanel{Width=216,Background=Paint("#101115")};Docked(root,side,Dock.Left);
        var footer=new StackPanel{Margin=new Thickness(20,16,20,22)};saved.Margin=new Thickness(3,0,0,12);Add(footer,saved);
        var reset=Btn("Restore defaults",()=>{
            if(MessageBox.Show(this,"Reset appearance, behaviour and Home layout? Startup and clipboard permissions are unchanged.","DynoPill",MessageBoxButton.OKCancel)==MessageBoxResult.OK){
                var persist=Get("persist","1");values.Clear();values["persist"]=persist;
                Set("reset",1);Page(page);
            }
        });Add(footer,reset);
var exit=Btn("Exit DynoPill",()=>{Flush();if(host!=IntPtr.Zero)PostMessage(host,0x0010,IntPtr.Zero,IntPtr.Zero);Close();});
exit.Margin=new Thickness(0,8,0,0);Add(footer,exit);Docked(side,footer,Dock.Bottom);
        var brand=Row();brand.Margin=new Thickness(20,27,12,23);
        var mark=Box(null,blue,0,9);mark.Width=32;mark.Height=16;mark.Margin=new Thickness(0,0,10,0);Add(brand,mark);Add(brand,Text("DynoPill",19,white,true));
        Docked(side,brand,Dock.Top);Add(side,navigation);
        foreach(int j in Enumerable.Range(0,tabs.Length)){
            var row=Row();var ico=Icon(icons[j]);ico.Margin=new Thickness(0,0,13,0);Add(row,ico);Add(row,Text(names[j],14));
            var b=Btn(row,()=>Page(j));b.HorizontalContentAlignment=HorizontalAlignment.Left;b.Margin=new Thickness(12,2,12,2);b.Height=43;
            AutomationProperties.SetName(b,names[j]);tabs[j]=b;Add(navigation,b);
        }
        main.Margin=new Thickness(33,27,33,40);scroll.Content=main;scroll.VerticalScrollBarVisibility=ScrollBarVisibility.Auto;Add(root,scroll);
        debounce.Interval=TimeSpan.FromMilliseconds(115);debounce.Tick+=(o,e)=>Flush();
        ticker.Interval=TimeSpan.FromSeconds(1);ticker.Tick+=(o,e)=>UpdatePreview();ticker.Start();
        Closing+=(o,e)=>{Flush();debounce.Stop();ticker.Stop();};
        KeyDown+=(o,e)=>{if(e.Key==Key.Escape&&!e.IsRepeat){e.Handled=true;Close();}};
        Page(0);
    }
    static Application liveApp;
    static DynoPillSettings liveWindow;
    public static int Open(string input){
        var ready=new System.Threading.ManualResetEvent(false);
        if(liveApp==null){
            var thread=new System.Threading.Thread(()=>{
                liveApp=new Application();liveApp.ShutdownMode=ShutdownMode.OnExplicitShutdown;
                using(var stream=Assembly.GetExecutingAssembly().GetManifestResourceStream("theme"))liveApp.Resources=(ResourceDictionary)XamlReader.Load(stream);
                ready.Set();liveApp.Run();
            });thread.SetApartmentState(System.Threading.ApartmentState.STA);thread.IsBackground=true;thread.Start();ready.WaitOne();
        }
        liveApp.Dispatcher.Invoke(new Action(()=>{
            if(liveWindow!=null){liveWindow.Activate();return;}
            var args=input.Split('|');
            host=new IntPtr(long.Parse(args[0]));monitors=Math.Max(1,int.Parse(args[1]));
            liveWindow=new DynoPillSettings(args);
            liveWindow.Closed+=(o,e)=>liveWindow=null;
            liveWindow.Show();
            liveWindow.Activate();
        }));
        return 0;
    }
    [STAThread] static void Main(string[] args){
        test=args.Length>0&&args[0]=="--test";
        if(test)path=Path.Combine(args[1],Guid.NewGuid().ToString("N")+".ini");
        else if(args.Length>=2){host=new IntPtr(long.Parse(args[0]));monitors=Math.Max(1,int.Parse(args[1]));}
        var app=new Application();
        using(var stream=Assembly.GetExecutingAssembly().GetManifestResourceStream("theme")){
            app.Resources=(ResourceDictionary)XamlReader.Load(stream);
        }
        var window=new DynoPillSettings(args);
        if(test){
            for(int i=0;i<5;i++){
                window.Page(i);
                var root=(FrameworkElement)window.Content;
                root.Measure(new Size(1024,760));root.Arrange(new Rect(0,0,1024,760));root.UpdateLayout();
                var bmp=new System.Windows.Media.Imaging.RenderTargetBitmap(1024,760,96,96,PixelFormats.Pbgra32);
                bmp.Render(root);
                var png=new System.Windows.Media.Imaging.PngBitmapEncoder();
                png.Frames.Add(System.Windows.Media.Imaging.BitmapFrame.Create(bmp));
                using(var output=File.Create(Path.Combine(args[1],"settings-"+i+".png")))png.Save(output);

            }
            window.Set("speed",125);window.Flush();if(new DynoPillSettings(args).N("speed",0)!=125)throw new Exception("Persistence failed");
            return;
        }
        app.Run(window);
    }
}
