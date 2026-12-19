//! Opt-in native egui input test on generated fixtures; never sends OS input.
use super::*;
pub(super) struct GestureSmoke {
    output: PathBuf, at: Instant, started: Instant, phase: usize,
    pointer: Option<Pos2>, events: Vec<egui::Event>, rows: Vec<serde_json::Value>,
    first: Option<MediaId>, target: Option<PathBuf>, start: Pos2, end: Pos2, volume: f32, scroll:f32,
}
impl GestureSmoke {
    pub(super) fn new(output: PathBuf) -> Self {
        Self {output,at:Instant::now(),started:Instant::now(),phase:0,pointer:None,events:vec![],rows:vec![],first:None,target:None,start:Pos2::ZERO,end:Pos2::ZERO,volume:0.,scroll:0.}
    }
    pub(super) fn inject(&mut self, raw:&mut egui::RawInput) {
        raw.events.clear();raw.focused=true;
        raw.events.push(self.pointer.map(egui::Event::PointerMoved).unwrap_or(egui::Event::PointerGone));
        raw.events.append(&mut self.events);
    }
    fn button(&mut self, pos:Pos2, pressed:bool) {
        self.pointer=Some(pos);
        self.events.push(egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:Default::default()});
    }
    fn volume_click(&mut self,r:Rect,position:f32) {
        let inset=r.height()/2.5;
        let pos=egui::pos2(r.left()+inset+position*(r.width()-2.*inset),r.center().y);
        self.button(pos,true);
    }
    fn volume_matches(&self,b:&Browser,wanted:f32)->bool {
        (b.volume-wanted).abs()<1. && b.player.as_ref().is_some_and(|p|p.lock().unwrap().number("volume").is_some_and(|v|(v-wanted as f64).abs()<1.))
    }
    fn ctrl_d(&mut self) {for pressed in [true,false] {self.events.push(egui::Event::Key{key:egui::Key::D,physical_key:Some(egui::Key::D),pressed,repeat:false,modifiers:egui::Modifiers::CTRL});}}
    fn next(&mut self) {self.phase+=1;self.at=Instant::now();}
    fn check(&mut self,b:&Browser,ctx:&egui::Context,name:&str,pass:bool) -> bool {
        self.rows.push(serde_json::json!({"name":name,"pass":pass,"detail":b.detail.as_ref().map(|v|v.id),"selection":b.selection.len(),"anchor":b.folder_location_anchor,"hint":b.gesture_state.hint.as_ref().map(|(s,_)|s),"volume":b.volume,"fullscreen":b.video_fullscreen.is_some(),"transport":b.detail_layout.transport.map(|r|[r.left(),r.top(),r.width(),r.height()]),"seek":b.detail_layout.seek.map(|r|[r.left(),r.top(),r.width(),r.height()]),"volume_control":b.detail_layout.volume.map(|r|[r.left(),r.top(),r.width(),r.height()]),"canvas":b.detail_layout.canvas.map(|r|[r.left(),r.top(),r.width(),r.height()]),"screen":[ctx.content_rect().width(),ctx.content_rect().height()],"time":b.player.as_ref().and_then(|p|p.lock().unwrap().number("time-pos")),"native":b.native_chrome.diagnostic()}));
        b.snapshot_image(ctx,&self.output.with_file_name(format!("gesture-{name}.png")).to_string_lossy());
        if !pass {self.finish(ctx,Some(name));}
        pass
    }
    fn finish(&mut self,ctx:&egui::Context,error:Option<&str>) {
        if let Some(parent)=self.output.parent() {let _=std::fs::create_dir_all(parent);}
        let report=serde_json::json!({"checks_pass":error.is_none(),"error":error,"version":env!("CARGO_PKG_VERSION"),"rows":self.rows,"scope":"Controlled native egui events and GPU screenshots on generated fixtures; not physical mouse acceptance"});
        let _=std::fs::write(&self.output,serde_json::to_vec_pretty(&report).unwrap());
        self.phase=255;ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
    pub(super) fn tick(&mut self,b:&mut Browser,ctx:&egui::Context) {
        if self.phase==255 {return;}
        ctx.request_repaint_after(Duration::from_millis(30));
        if self.started.elapsed()>Duration::from_secs(65) {self.finish(ctx,Some("timeout"));return;}
        if self.at.elapsed()<Duration::from_millis(170) {return;}
        match self.phase {
            0=> {
                let Some(p)=&b.prepared else{return;};
                if b.scan_busy || b.prepare_dirty || p.view.sequence.len()<3 {return;}
                self.first=p.view.sequence.first().copied();b.open_detail(self.first.unwrap());self.next();
            },
            1 | 6 | 11=> {
                let Some(canvas)=b.detail_layout.canvas else{return;};
                self.start=canvas.center();self.end=self.start+match self.phase {1=>egui::vec2(-100.,0.),6=>egui::vec2(100.,0.),_=>egui::vec2(0.,100.)};
                self.button(self.start,true);self.next();
            },
            2 | 7 | 12 | 17 | 22 | 28=>{self.pointer=Some(self.end);self.next();},
            3 | 8 | 13 | 18 | 23 | 29=> {
                let expected=matches!(self.phase,3|8|13|18|29);
                let has=b.gesture_state.hint.is_some();
                if !self.check(b,ctx,&format!("preview-{}",self.phase),has==expected){return;}
                self.button(self.end,false);self.next();
            },
            4=>{if !self.check(b,ctx,"swipe-left-next",b.detail.as_ref().is_some_and(|v|Some(v.id)!=self.first)){return;}self.next();},
            5 | 10 | 15 | 20 | 26 | 31=>self.next(),
            9=>{if !self.check(b,ctx,"swipe-right-previous",b.detail.as_ref().map(|v|v.id)==self.first){return;}self.next();},
            14=>{if !self.check(b,ctx,"swipe-down-back",b.detail.is_none()){return;}self.next();},
            16=>{
                let Some(p)=&b.prepared else{return;};
                self.target=b.gesture_folder_target(p,false,false);
                let Some(r)=b.list_viewport else{return;};
                self.start=egui::pos2(r.right()-40.,r.center().y);self.end=self.start-egui::vec2(0.,100.);
                self.button(self.start,true);self.next();
            },
            19=>{if !self.check(b,ctx,"list-next-folder",self.target.is_some() && b.folder_location_anchor==self.target){return;}b.selection.insert(self.first.unwrap());self.scroll=b.scroll_y;self.next();},
            21=>{self.button(self.start,true);self.next();},
            24=>{if !self.check(b,ctx,"selection-suppresses-gesture",(b.scroll_y-self.scroll).abs()<2. && b.gesture_state.start.is_none()){return;}b.selection.clear();self.next();},
            25=>{
                let video=b.prepared.as_ref().and_then(|p|p.view.sequence.iter().find(|id|p.snapshot.files[p.lookup[id]].file.kind==MediaKind::Video).copied());
                let Some(id)=video else{self.finish(ctx,Some("missing generated video"));return;};
                b.open_detail(id);self.next();
            },
            27=>{let Some(c)=b.detail_layout.canvas else{return;};self.start=c.center();self.end=self.start-egui::vec2(0.,100.);self.button(self.start,true);self.next();},
            30=>{if !self.check(b,ctx,"swipe-up-fullscreen",b.video_fullscreen.is_some()){return;}b.exit_video_fullscreen();self.next();},
            32=>{
                let Some(r)=b.detail_layout.volume else{return;};
                if b.player.as_ref().is_none_or(|p|!p.lock().unwrap().ready()){return;}
                self.volume=b.volume;self.pointer=Some(r.center());
                self.events.push(egui::Event::MouseWheel{unit:egui::MouseWheelUnit::Line,delta:egui::vec2(0.,1.),phase:egui::TouchPhase::Move,source:egui::MouseWheelSource::Wheel,modifiers:Default::default()});self.next();
            },
            33=>{if !self.check(b,ctx,"volume-wheel",(b.volume-self.volume-5.).abs()<0.01){return;}b.gestures.enabled=false;self.next();},
            34=>{let c=b.detail_layout.canvas.unwrap();self.start=c.center();self.end=self.start+egui::vec2(0.,100.);self.button(self.start,true);self.next();},
            35=>{self.pointer=Some(self.end);self.next();},
            36=>{self.button(self.end,false);self.next();},
            37=>{if !self.check(b,ctx,"disabled-keeps-detail",b.detail.is_some()){return;}b.gestures=Default::default();
                let path=b.detail.as_ref().and_then(|v|b.prepared.as_ref().map(|p|p.snapshot.files[p.lookup[&v.id]].file.parent.clone()));
                b.close_detail();if let Some(path)=path {b.jump_to_media_folder(&path);}
                self.next();},
            38=>{
                let video=b.prepared.as_ref().and_then(|p|p.view.sequence.iter().find(|id|p.snapshot.files[p.lookup[id]].file.kind==MediaKind::Video).copied());
                if let Some(rect)=video.and_then(|id|b.list_regions.get(&id)) {self.pointer=Some(rect.center());self.next();}
            },
            39=>{
                let Some(bar)=b.preview_controls_rect else{return;};
                let Some(region)=b.volume_regions.first().copied() else{return;};
                if !self.check(b,ctx,"list-compact-controls",bar.height()<=52.1 && b.preview_seek_rect.is_some_and(|s|bar.contains_rect(s))){return;}
                self.volume=b.volume;self.pointer=Some(region.center());
                self.events.push(egui::Event::MouseWheel{unit:egui::MouseWheelUnit::Line,delta:egui::vec2(0.,-1.),phase:egui::TouchPhase::Move,source:egui::MouseWheelSource::Wheel,modifiers:Default::default()});self.next();
            },
            40=>{if !self.check(b,ctx,"list-volume-wheel",(b.volume-self.volume+5.).abs()<0.01){return;}
                let Some(p)=&b.prepared else{return;};let path=p.snapshot.files[p.lookup[&self.first.unwrap()]].file.parent.clone();
                b.jump_to_media_folder(&path);self.pointer=None;self.next();
            },
            41=>{
                let mut cards:Vec<_>=b.list_regions.iter().map(|(id,r)|(*id,*r)).collect();cards.sort_by_key(|(id,_)|*id);
                if cards.len()<2 {return;}
                b.selection.insert(cards[0].0);self.first=Some(cards[1].0);
                self.start=cards[0].1.center();self.end=cards[1].1.center();self.button(self.start,true);self.next();
            },
            42=>{self.pointer=Some(self.end);self.next();},
            43=>{self.button(self.end,false);self.next();},
            44=>{if !self.check(b,ctx,"paint-selection-wins",b.selection.contains(&self.first.unwrap()) && b.gesture_state.hint.is_none()){return;}
                b.selection.clear();b.workspace.settings_open=true;b.workspace.category=workspace_ui::Category::Shortcuts;self.next();
            },
            45=>{if !self.check(b,ctx,"gesture-settings",b.workspace.settings_open){return;}self.next();},
            46=>{
                b.workspace.settings_open=false;b.target_width=840.;b.prepare_dirty=true;b.prepare_after=Instant::now();
                if let Some(p)=&b.prepared {if let Some(v)=p.snapshot.files.iter().find(|r|r.file.kind==MediaKind::Video) {let path=v.file.parent.clone();b.jump_to_media_folder(&path);}}
                self.next();
            },
            47=>{if b.prepare_dirty {return;}
                if let Some(p)=&b.prepared {if let Some(v)=p.snapshot.files.iter().find(|r|r.file.kind==MediaKind::Video) {if let Some(rect)=b.list_regions.get(&v.id) {self.pointer=Some(rect.center());self.next();}}}
            },
            48=>{let Some(bar)=b.preview_controls_rect else{return;};
                if !self.check(b,ctx,"list-wide-controls",bar.width()>320. && bar.height()<=52.1 && b.volume_regions.len()>=2 && b.preview_seek_rect.is_some_and(|r|bar.contains_rect(r))){return;}
                self.next();
            },
            49=>{
                let Some(p)=&b.prepared else{return;};
                if !p.snapshot.root.components().any(|c|c.as_os_str().to_string_lossy().starts_with("gesture-owned-")) {self.finish(ctx,Some("unsafe notice fixture"));return;}
                if let Some(id)=p.snapshot.files.iter().find(|r|r.file.kind==MediaKind::Video).map(|r|r.id) {b.open_detail(id);self.next();}
            },
            50=>{if b.player.as_ref().is_none_or(|p|!p.lock().unwrap().ready()){return;}b.request_seek(5.,false);self.next();},
            51=>{if !self.check(b,ctx,"unified-seek-notice",b.seek_notice.is_some()){return;}self.next();},
            52=>{b.begin_trash();self.next();},
            53=>{if !self.check(b,ctx,"unified-delete-undo",b.pending_trash.is_some() && b.trash_undo_button.is_some() && b.trash_operation.is_none()){return;}self.next();},
            54=>{if let Some(r)=b.trash_undo_button {for pressed in [true,false] {self.button(r.center(),pressed);}}self.next();},
            55=>{if !self.check(b,ctx,"unified-delete-undo-click",b.pending_trash.is_none() && b.detail.is_some() && b.trash_operation.is_none()){return;}self.next();},
            56=>{if let Some(id)=b.prepared.as_ref().and_then(|p|p.snapshot.files.iter().find(|r|r.file.kind==MediaKind::Image).map(|r|r.id)) {self.first=Some(id);b.open_detail(id);ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));self.next();}},
            57=>{if ctx.input(|i|i.viewport().maximized)!=Some(true){return;}let c=b.detail_layout.canvas.unwrap();self.start=c.center();self.end=self.start-egui::vec2(0.,100.);self.button(self.start,true);self.next();},
            58=>{self.pointer=Some(self.end);self.next();},
            59=>{self.button(self.end,false);self.next();},
            60=>{if ctx.input(|i|i.viewport().fullscreen)!=Some(true){return;}
                if !self.check(b,ctx,"photo-gesture-fullscreen",b.video_fullscreen.is_some() && b.detail_layout.canvas.is_some_and(|r|(r.size()-ctx.content_rect().size()).length()<1.) && b.detail_layout.header.is_none() && b.detail_layout.strip.is_none()){return;}
                self.ctrl_d();self.next();
            },
            61=>{let path=b.prepared.as_ref().map(|p|p.snapshot.files[p.lookup[&self.first.unwrap()]].file.path.clone()).unwrap();
                if !self.check(b,ctx,"ctrl-d-photo-add",b.features.favorites.paths.contains(&path)){return;}self.ctrl_d();self.next();},
            62=>{if !self.check(b,ctx,"ctrl-d-photo-remove",b.features.favorites.paths.is_empty()){return;}b.workspace.command_open=true;self.ctrl_d();self.next();},
            63=>{if !self.check(b,ctx,"ctrl-d-input-blocked",b.features.favorites.paths.is_empty()){return;}b.workspace.command_open=false;
                for pressed in [true,false] {self.events.push(egui::Event::Key{key:egui::Key::Escape,physical_key:Some(egui::Key::Escape),pressed,repeat:false,modifiers:Default::default()});}self.next();},
            64=>{if ctx.input(|i|i.viewport().fullscreen)==Some(true){return;}
                if !self.check(b,ctx,"photo-exit-restores-maximized",b.detail.is_some() && b.video_fullscreen.is_none() && ctx.input(|i|i.viewport().maximized)==Some(true)){return;}
                b.close_detail();if let Some(p)=&b.prepared {b.selection=p.snapshot.files.iter().filter(|r|r.file.kind==MediaKind::Image).take(2).map(|r|r.id).collect();}self.ctrl_d();self.next();},
            65=>{if !self.check(b,ctx,"ctrl-d-list-batch-add",b.features.favorites.paths.len()==2){return;}self.ctrl_d();self.next();},
            66=>{if !self.check(b,ctx,"ctrl-d-list-batch-remove",b.features.favorites.paths.is_empty()){return;}b.selection.clear();
                if let Some(id)=b.prepared.as_ref().and_then(|p|p.snapshot.files.iter().find(|r|r.file.kind==MediaKind::Video).map(|r|r.id)){b.open_detail(id);}self.next();},
            67=>{if b.player.as_ref().is_none_or(|p|!p.lock().unwrap().ready()){return;}b.restore_flight=true;self.next();},
            68=>{if !self.check(b,ctx,"loading-card-forced-state",b.restore_flight){return;}self.next();},
            69=>{b.restore_flight=false;self.next();},
            70 | 72 | 74=>{let Some(r)=b.detail_layout.volume else{return;};let position=match self.phase {70=>0.35,72=>0.7,_=>1.};self.volume_click(r,position);self.next();},
            71 | 73 | 75=>{let wanted=match self.phase {71=>50.,73=>100.,_=>400.};if !self.check(b,ctx,&format!("detail-volume-rail-{wanted}"),self.volume_matches(b,wanted)){return;}self.button(self.pointer.unwrap(),false);self.next();},
            76=>{let path=b.detail.as_ref().and_then(|v|b.prepared.as_ref().map(|p|p.snapshot.files[p.lookup[&v.id]].file.parent.clone()));b.close_detail();if let Some(path)=path{b.jump_to_media_folder(&path);}self.next();},
            77=>{let id=b.prepared.as_ref().and_then(|p|p.snapshot.files.iter().find(|r|r.file.kind==MediaKind::Video).map(|r|r.id));if let Some(r)=id.and_then(|id|b.list_regions.get(&id)){self.pointer=Some(r.center());self.next();}},
            78=>{if b.preview_volume_rect.is_some() {self.next();}},
            79 | 81 | 83=>{let Some(r)=b.preview_volume_rect else{return;};let position=match self.phase{79=>0.35,81=>0.7,_=>1.};self.volume_click(r,position);self.next();},
            80 | 82 | 84=>{let wanted=match self.phase{80=>50.,82=>100.,_=>400.};if !self.check(b,ctx,&format!("list-volume-rail-{wanted}"),self.volume_matches(b,wanted)){return;}self.button(self.pointer.unwrap(),false);self.next();},
            85=>{let id=b.prepared.as_ref().and_then(|p|p.snapshot.files.iter().find(|r|r.file.kind==MediaKind::Video).map(|r|r.id));if let Some(id)=id {b.open_detail(id);self.next();}},
            86=>{if b.player.as_ref().is_none_or(|p|!p.lock().unwrap().has_presented_frame()){return;}
                b.player.as_ref().unwrap().lock().unwrap().set("pause","yes").ok();b.toggle_video_fullscreen();self.next();},
            87=>{if ctx.input(|i|i.viewport().fullscreen)!=Some(true){return;}self.pointer=Some(ctx.content_rect().center());self.next();},
            88=>{if !self.check(b,ctx,"fullscreen-move-shows-controls",b.detail_layout.transport.is_some() && b.detail_layout.seek.is_some() && b.detail_layout.volume.is_some() && b.detail_layout.strip.is_none() && b.detail_layout.canvas.is_some_and(|r|(r.size()-ctx.content_rect().size()).length()<1.)){return;}self.next();},
            89=>{if self.at.elapsed()<Duration::from_millis(2300){return;}
                if !self.check(b,ctx,"fullscreen-idle-keeps-transport-hides-arrows",b.detail_layout.seek.is_some() && b.detail_layout.volume.is_some() && b.detail_layout.arrows.is_empty()){return;}self.next();},
            90=>{self.pointer=Some(ctx.content_rect().center()+egui::vec2(10.,0.));self.next();},
            91=>{let Some(r)=b.detail_layout.volume else{return;};if !self.check(b,ctx,"fullscreen-move-restores-arrows",!b.detail_layout.arrows.is_empty() && b.detail_layout.seek.is_some()){return;}self.volume_click(r,0.7);self.next();},
            92=>{if !self.check(b,ctx,"fullscreen-volume-100",self.volume_matches(b,100.)){return;}self.button(self.pointer.unwrap(),false);self.next();},
            93=>{if self.at.elapsed()<Duration::from_millis(2300){return;}
                if !self.check(b,ctx,"fullscreen-hover-keeps-controls",b.detail_layout.transport.is_some()){return;}
                let Some(r)=b.detail_layout.seek else{return;};self.button(r.center(),true);self.next();},
            94=>{let ready=b.player.as_ref().is_some_and(|p|p.lock().unwrap().number("time-pos").is_some_and(|v|(v-30.).abs()<1.));if !ready && self.at.elapsed()<Duration::from_secs(3){return;}
                if !self.check(b,ctx,"fullscreen-seek-no-pause-leak",ready && b.player.as_ref().is_some_and(|p|p.lock().unwrap().paused_intent())){return;}self.pointer=Some(ctx.content_rect().center());self.next();},
            95=>{if self.at.elapsed()<Duration::from_millis(2300){return;}
                if !self.check(b,ctx,"fullscreen-drag-outside-keeps-controls",b.detail_layout.transport.is_some()){return;}self.button(self.pointer.unwrap(),false);self.next();},
            96=>{if self.at.elapsed()<Duration::from_millis(2300){
                    if self.at.elapsed()<Duration::from_millis(1800) && b.detail_layout.transport.is_none() {self.check(b,ctx,"fullscreen-release-delay",false);}return;}
                if !self.check(b,ctx,"fullscreen-release-idle-hides-arrows",b.detail_layout.seek.is_some() && b.detail_layout.arrows.is_empty()){return;}b.exit_video_fullscreen();self.next();},
            97=>{if ctx.input(|i|i.viewport().fullscreen)==Some(true){return;}
                if !self.check(b,ctx,"fullscreen-exit-restores-transport",b.detail_layout.transport.is_some() && b.video_fullscreen.is_none()){return;}
                b.gestures.distance=88.;b.gestures.videos_only=true;b.gestures.detail[2]=gestures::GestureAction::None;self.finish(ctx,None);},
            _=>self.finish(ctx,Some("invalid phase")),
        }
    }
}
