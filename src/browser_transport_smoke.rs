//! Opt-in actual raw-key routing with generated PNG/FLV media and isolated settings.
use super::*;
pub(super) struct TransportSmoke {
    output: PathBuf, restart: bool, started: Instant, at: Instant, phase: u8,
    before_step:f64, case: usize, round: u8, sent: bool, focus: bool, events: Vec<egui::Event>,
    ids: Vec<MediaId>, rows: Vec<serde_json::Value>,
}
impl TransportSmoke {
    pub fn new(output: PathBuf, restart: bool) -> Self {
        Self { output,restart,started:Instant::now(),at:Instant::now(),phase:0,before_step:0.,case:0,round:0,sent:false,
            focus:true,events:vec![],ids:vec![],rows:vec![] }
    }
    pub fn inject(&mut self, raw: &mut egui::RawInput) {
        raw.events.clear(); raw.events.push(egui::Event::PointerGone); raw.focused=self.focus;
        raw.events.append(&mut self.events);
    }
    fn key(&mut self,key:egui::Key,modifiers:egui::Modifiers,repeat:bool) {
        for pressed in [true,false] { self.events.push(egui::Event::Key {
            key,physical_key:Some(key),pressed,repeat:repeat && pressed,modifiers }); }
        self.at=Instant::now();
    }
    fn keys(&mut self) {
        self.key(egui::Key::ArrowUp,egui::Modifiers::CTRL,false);
        for key in [egui::Key::ArrowUp,egui::Key::ArrowRight,egui::Key::M] {self.key(key,egui::Modifiers::NONE,false);}
    }
    fn go(&mut self,phase:u8) {self.phase=phase;self.at=Instant::now();self.sent=false;}
    fn capture(&mut self,b:&Browser,name:&str) {
        self.rows.push(serde_json::json!({"name":name,"phase":self.phase,"case":self.case,"round":self.round,
            "detail":b.detail.as_ref().map(|v|v.id),"volume":b.volume,"speed":b.playback_speed,"muted":b.muted,
            "fullscreen":b.video_fullscreen.is_some(),"focus":self.focus,
            "phase_ms":self.at.elapsed().as_secs_f64()*1000.,
            "hover_hits":b.preview.hits,"hover_decodes":b.preview.decodes,
            "player":b.player.as_ref().map(|p|{let p=p.lock().unwrap();serde_json::json!({"speed":p.number("speed"),
                "sub_delay":p.number("sub-delay"),"audio_delay":p.number("audio-delay"),"volume":p.number("volume"),"mute":p.text("mute"),"time":p.number("time-pos"),"pause":p.text("pause"),"ready":p.has_presented_frame()})})}));
    }
    fn finish(&mut self,b:&Browser,ctx:&egui::Context,error:Option<String>) {
        self.capture(b,"finished");
        let report=serde_json::json!({"checks_pass":error.is_none(),"error":error,"version":env!("CARGO_PKG_VERSION"),
            "rows":self.rows,"restart":self.restart,"scope":"Actual egui raw keys, mpv observed speed/volume/mute/time, normal/fullscreen and generated PNG/FLV. Controlled application focus, not physical keyboard/audio certification."});
        let _=std::fs::write(&self.output,serde_json::to_vec_pretty(&report).unwrap());
        self.phase=255;ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
    pub fn tick(&mut self,b:&mut Browser,ctx:&egui::Context) {
        if self.phase==255 {return;}
        ctx.request_repaint_after(Duration::from_millis(15));
        if self.started.elapsed()>Duration::from_secs(100) {self.finish(b,ctx,Some(format!("Transport timeout phase {} case {}",self.phase,self.case)));return;}
        if let Err(error)=self.step(b,ctx) {self.finish(b,ctx,Some(error));}
    }
    fn ready(b:&Browser)->bool { !b.scan_busy && !b.prepare_dirty && b.prepared.as_ref().is_some_and(|p|
        p.snapshot.finished && p.snapshot.generation==b.generation && p.revision==b.revision) }
    fn video_ready(&self,b:&Browser,index:usize)->bool {
        b.detail.as_ref().is_some_and(|d|d.id==self.ids[index]) && b.player_media==Some(self.ids[index])
            && b.player.as_ref().is_some_and(|p|p.lock().unwrap().has_presented_frame())
    }
    fn unchanged(b:&Browser)->bool { (b.playback_speed-1.).abs()<0.001 && (b.volume-70.).abs()<0.01 && b.muted }
    fn step(&mut self,b:&mut Browser,ctx:&egui::Context)->Result<(),String> {
        use egui::{Key as K,Modifiers as M};
        match self.phase {
            0=>{
                if !Self::ready(b) {return Ok(());}
                let parent=std::fs::canonicalize(b.data_dir.parent().ok_or("No isolated data parent")?).map_err(|e|e.to_string())?;
                let target=std::fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("target")).map_err(|e|e.to_string())?;
                if parent.parent()!=Some(target.as_path()) || !parent.file_name().is_some_and(|n|n.to_string_lossy().starts_with("transport-owned-"))
                    || std::fs::read(parent.join(".transport-owned")).ok().as_deref()!=Some(b"generated transport fixtures only") {return Err("Not an owned transport fixture".into());}
                let p=b.prepared.as_ref().unwrap();
                if p.snapshot.files.len()!=4 || p.snapshot.files.iter().filter(|r|r.file.kind==MediaKind::Video).count()!=2 {return Err("FLV/PNG scan counts differ from 2+2".into());}
                self.ids=["01.png","02.flv","03.png","04.FLV"].iter().map(|name|p.snapshot.files.iter()
                    .find(|r|r.file.path.file_name().is_some_and(|n|n==*name)).map(|r|r.id).ok_or("Missing generated media")).collect::<Result<Vec<_>,_>>()?;
                if self.restart {
                    if (b.playback_speed-1.25).abs()>0.001 {return Err("Playback speed not restored after restart".into());}
                    b.open_detail(self.ids[1]);self.go(20);
                }else{
                    b.volume=70.;b.muted=true;b.playback_speed=1.;b.open_detail(self.ids[1]);self.go(1);
                }
            }
            1=>{
                if !self.video_ready(b,1) {return Ok(());}
                if self.round==1 && ctx.input(|i|i.viewport().fullscreen)!=Some(true) {return Ok(());}
                b.player.as_ref().unwrap().lock().unwrap().set("pause","yes")?;
                b.request_seek(10.,true);self.case=0;self.go(2);
            }
            2=>{
                if (b.player.as_ref().unwrap().lock().unwrap().number("time-pos").unwrap_or(-10.)-10.).abs()>0.3 {return Ok(());}
                if b.seek_flight.is_some() || self.at.elapsed()<Duration::from_millis(350){return Ok(())}
                self.before_step=b.player.as_ref().unwrap().lock().unwrap().number("time-pos").unwrap();
                self.capture(b,"before-frame");
                self.key(K::F,M::NONE,false);self.go(30);
            }
            30=>{
                if self.at.elapsed()<Duration::from_millis(350){return Ok(())}
                let p=b.player.as_ref().unwrap().lock().unwrap();
                let delta=p.number("time-pos").unwrap_or(0.)-self.before_step;
                if p.text("pause").as_deref()!=Some("yes") || (delta-1./15.).abs()>0.015 {
                    if self.at.elapsed()<Duration::from_secs(3){return Ok(())}
                    return Err(format!("Frame step moved {delta}s"));
                }
                drop(p);self.capture(b,"frame-step");
                for (i,v) in [(0,150),(1,-100)]{
                    b.actions.pending=Some(actions::Change::Delay(i,v));b.apply_options();
                }
                self.go(31);
            }
            31=>{
                let p=b.player.as_ref().unwrap().lock().unwrap();
                if !p.number("sub-delay").is_some_and(|n|(n-0.15).abs()<0.001) || !p.number("audio-delay").is_some_and(|n|(n+0.1).abs()<0.001) {return Ok(())}
                drop(p);
                self.capture(b,"sync-adjusted");
                for i in 0..2{b.actions.pending=Some(actions::Change::Delay(i,0));b.apply_options();}
                self.go(32);
            }
            32=>{
                if let Some(rect)=b.detail_layout.seek {self.events.push(egui::Event::PointerMoved(rect.center()));}
                if b.preview.ready(){
                    self.capture(b,"hover-ready");
                    if self.round==0{
                        b.snapshot_image(ctx,"transport-preview.png");
                        self.go(40);
                    }else{
                        b.snapshot_image(ctx,"transport-preview-fullscreen.png");
                        self.go(3);
                    }
                }else if self.at.elapsed()>Duration::from_secs(10){return Err("No hover frame".into());}
            }
            40=>{
                if let Some(rect)=b.detail_layout.seek {self.events.push(egui::Event::PointerMoved(rect.center()));}
                if self.at.elapsed() >= Duration::from_millis(100) {
                    b.preview.clear();
                    self.go(39);
                }
            }
            39=>{
                if let Some(rect)=b.detail_layout.seek {self.events.push(egui::Event::PointerMoved(rect.center()));}
                if b.preview.ready() {
                    if b.preview.hits == 0 || b.preview.decodes != 1 {return Err("Preview was decoded again".into());}
                    self.capture(b,"hover-reused");self.go(51);
                }else if self.at.elapsed()>Duration::from_secs(5){return Err("Preview reuse timeout".into());}
            }
            51 | 52 => {
                let rect=b.detail_layout.seek.ok_or("No seek rail")?;
                let fraction=if self.phase==51 {0.78} else {0.22};
                let pos=egui::pos2(rect.left()+fraction*rect.width(),rect.center().y);
                self.events.push(egui::Event::PointerMoved(pos));
                if self.at.elapsed()>Duration::from_secs(6){return Err("Moving preview timeout".into());}
                if b.preview.ready() && b.preview.decodes >= (self.phase-49) as u64 {
                    if self.phase==51 {
                        self.capture(b,"hover-forward");
                        b.snapshot_image(ctx,"transport-forward.png");
                        self.go(52);
                    } else {
                        self.capture(b,"hover-backward");
                        b.snapshot_image(ctx,"transport-backward.png");
                        self.go(33);
                    }
                }
            }
            33=>{
                let pos=b.detail_layout.speed.ok_or("No speed menu")?.center();
                self.events.push(egui::Event::PointerMoved(pos));
                for pressed in [true,false]{self.events.push(egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:M::NONE});}
                self.go(34);
            }
            34=>{
                if self.at.elapsed()<Duration::from_millis(350){return Ok(())}
                if !egui::Popup::is_any_open(ctx){return Err("Speed menu not opened".into())}
                b.snapshot_image(ctx,"transport-options.png");
                self.key(K::Escape,M::NONE,false);self.go(35);
            }
            35=>{
                if self.at.elapsed()>Duration::from_millis(180) && !egui::Popup::is_any_open(ctx){
                    b.open_detail(self.ids[3]);
                    self.go(36);
                }
            }
            36=>{
                if !self.video_ready(b,3){return Ok(())}
                let (version,position)=b.positions.get(&self.ids[1]).ok_or("No remembered position")?;
                let p=b.prepared.as_ref().unwrap();
                if *version!=p.snapshot.files[p.lookup[&self.ids[1]]].file.fingerprint || (*position-10.).abs()>0.3 {
                    return Err("Saved position does not match loaded version".into());
                }
                b.open_detail(self.ids[1]);
                b.resume_pause_override=Some(true);
                self.go(37);
            }
            37=>{
                if !self.video_ready(b,1) || b.resume_starting || b.restore_flight { return Ok(()) }
                let player=b.player.as_ref().unwrap().lock().unwrap();
                if !player.number("time-pos").is_some_and(|t|(t-10.).abs()<0.3){return Ok(())}
                drop(player);
                self.capture(b,"resume-same-version");
                self.go(3);
            }
            3=>{
                let cases=[(K::ArrowRight,M::NONE,false,0,15.),(K::ArrowRight,M::NONE,true,0,20.),(K::ArrowLeft,M::NONE,false,0,15.),
                    (K::ArrowUp,M::NONE,false,1,75.),(K::ArrowDown,M::NONE,false,1,70.),
                    (K::ArrowUp,M::CTRL,false,2,1.25),(K::ArrowDown,M::CTRL,false,2,1.),
                    (K::M,M::NONE,false,3,0.),(K::M,M::NONE,true,3,0.),(K::M,M::NONE,false,3,1.),
                    (K::ArrowUp,M::CTRL,false,2,1.25),(K::R,M::NONE,false,2,1.),(K::Home,M::NONE,false,4,0.)];
                if self.case==cases.len() {
                    if self.round==0 {self.round=1;b.toggle_video_fullscreen();self.go(1);}
                    else {b.exit_video_fullscreen();b.open_detail(self.ids[2]);self.go(4);}
                    return Ok(());
                }
                let (key,mods,repeat,kind,value)=cases[self.case];
                if !self.sent {self.key(key,mods,repeat);self.sent=true;return Ok(());}
                if self.at.elapsed()<Duration::from_millis(170) {return Ok(());}
                if b.detail.as_ref().map(|v|v.id)!=Some(self.ids[1]) {return Err("Video key navigated to another item".into());}
                let p=b.player.as_ref().unwrap().lock().unwrap();
                let matched=match kind {
                    0=>(p.number("time-pos").unwrap_or(-10.)-value).abs()<0.35,
                    1=>(p.number("volume").unwrap_or(-10.)-value).abs()<0.1 && (b.volume as f64-value).abs()<0.1,
                    2=>(p.number("speed").unwrap_or(-10.)-value).abs()<0.001 && (b.playback_speed-value).abs()<0.001,
                    3=>p.text("mute").as_deref()==Some(if value==1. {"yes"}else{"no"}) && b.muted==(value==1.),
                    _=>p.number("time-pos").is_some_and(|v|v<1.5) && !p.paused_intent(),
                };drop(p);
                if !matched {if self.at.elapsed()>Duration::from_secs(4) {return Err(format!("Key {key:?} case {} not applied",self.case));}return Ok(());}
                if kind == 1 && key == K::ArrowUp && !repeat {
                    b.snapshot_image(ctx, if self.round == 0 { "volume-window.png" } else { "volume-fullscreen.png" });
                }
                self.capture(b,&format!("key-{key:?}"));self.case+=1;self.sent=false;
            }
            4=>{
                if self.at.elapsed()<Duration::from_millis(200) {return Ok(());}
                if !self.sent {
                    for (key,m) in [(K::F,M::NONE),(K::ArrowUp,M::CTRL),(K::ArrowDown,M::CTRL),(K::ArrowUp,M::NONE),(K::ArrowDown,M::NONE),(K::M,M::NONE),(K::R,M::NONE),(K::Home,M::NONE)] {self.key(key,m,false);}
                    self.sent=true;return Ok(());
                }
                if b.detail.as_ref().map(|v|v.id)!=Some(self.ids[2]) || !Self::unchanged(b) {return Err("Video bindings leaked into photo".into());}
                self.capture(b,"photo-ignores-video-controls");self.key(K::F2,M::NONE,false);self.go(41);
            }
            41=>{
                if self.at.elapsed()<Duration::from_millis(240){return Ok(())}
                if !b.actions.modal(){return Err("F2 dialog missing".into())}
                b.snapshot_image(ctx,"transport-rename.png");
                self.key(K::Escape,M::NONE,false);self.go(42);
            }
            42=>{
                if self.at.elapsed()<Duration::from_millis(240){return Ok(())}
                if b.actions.modal() || b.detail.as_ref().map(|v|v.id)!=Some(self.ids[2]) {return Err("Rename cancel did not restore detail".into())}
                self.capture(b,"rename-cancel");self.key(K::ArrowLeft,M::NONE,false);self.go(5);
            }
            5=>{
                if b.detail.as_ref().map(|v|v.id)!=Some(self.ids[1]) {return Ok(());}
                self.capture(b,"photo-left-previous");b.open_detail(self.ids[2]);self.go(6);
            }
            6=>{
                if self.at.elapsed()<Duration::from_millis(180) {return Ok(());}
                self.key(K::ArrowRight,M::NONE,false);self.go(7);
            }
            7=>{
                if !self.video_ready(b,3) {return Ok(());}
                self.capture(b,"photo-right-next-flv1");self.focus=false;self.keys();self.go(8);
            }
            8=>{
                if self.at.elapsed()<Duration::from_millis(200) {return Ok(());}
                if !Self::unchanged(b) || b.detail.as_ref().map(|v|v.id)!=Some(self.ids[3]) {return Err("Unfocused input changed playback".into());}
                self.capture(b,"unfocused-controls-blocked");self.focus=true;b.workspace.command_open=true;self.go(9);
            }
            9=>{
                if self.at.elapsed()<Duration::from_millis(200) {return Ok(());}
                if !self.sent {self.keys();self.sent=true;return Ok(());}
                if !Self::unchanged(b) || b.detail.as_ref().map(|v|v.id)!=Some(self.ids[3]) {return Err("Command editor input changed playback".into());}
                self.capture(b,"command-editor-controls-blocked");b.workspace.command_open=false;self.go(10);
            }
            10=>{
                if self.at.elapsed()<Duration::from_millis(300) {return Ok(());}
                self.key(K::ArrowUp,M::CTRL,false);self.go(11);
            }
            11=>{
                if self.at.elapsed()<Duration::from_millis(200) {return Ok(());}
                if (b.playback_speed-1.25).abs()>0.001 {return Err("Controls did not resume after editor closed".into());}
                self.capture(b,"save-selected-speed");self.finish(b,ctx,None);
            }
            20=>{
                if !self.video_ready(b,1) {return Ok(());}
                if b.player.as_ref().unwrap().lock().unwrap().number("speed").is_some_and(|v|(v-1.25).abs()<0.001) {
                    self.capture(b,"restart-applies-selected-speed-to-mpv");self.finish(b,ctx,None);
                }
            }
            _=>{}
        }
        Ok(())
    }
}
