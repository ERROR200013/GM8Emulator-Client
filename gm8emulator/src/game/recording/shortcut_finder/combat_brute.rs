//! Native input search for rooms whose exit does not exist until a boss is defeated.
//! No world/HP fields are written. Every branch is advanced with the normal input and collision pipeline.
use super::*;

const HORIZON: usize = 48;
const H_MODES: usize = 8;
const J_MODES: usize = 8;
const ACTIONS: usize = H_MODES * J_MODES;
const WIDTH: usize = 3;
const BACKUPS: usize = 9;
const BACKUP_LAYERS: usize = 14;
const MAX_RECOVERIES: usize = 160;
const BASE_FRAMES: usize = 4096;
const STALL_FRAMES: usize = 2048;
const HARD_FRAMES: usize = 16_384;
const WAIT_EXIT_MAX_FRAMES: usize = 16_384;
const WAIT_EXIT_CHUNK: usize = 64;

fn spent_budget(frames: usize, last_improved: usize) -> bool {
    frames >= HARD_FRAMES || (frames >= BASE_FRAMES && frames.saturating_sub(last_improved) >= STALL_FRAMES)
}

#[derive(Clone, Copy)]
struct BossInfo {
    oid: i32,
    x: f64,
    bbox_top: f64,
    bbox_bot: f64,
    hp: i32,
    max_hp: i32,
    invuln: bool,
}

#[derive(Clone, Copy)]
struct DoorInfo {
    x: f64,
    y: f64,
    room_to: Option<i32>,
    alarm_armed: bool,
}

fn inspect_door(game: &Game, from_room: i32, door_oid: i32, destination_field: Option<usize>) -> Option<DoorInfo> {
    let handle = game.room.instance_list.iter_by_identity(door_oid).next(&game.room.instance_list)?;
    let inst = game.room.instance_list.get(handle);
    let room_to = destination_field.and_then(|fid| {
        let target = inst.fields.borrow().get(&fid)?.get(0)?.as_real()?.to_i32();
        (target != from_room && game.assets.rooms.get_asset(target).is_some()).then_some(target)
    });
    let alarm_armed = inst.alarms.borrow().get(&0).copied().unwrap_or(-1) > 0;
    Some(DoorInfo {
        x: inst.x.get().into_inner(),
        y: inst.y.get().into_inner(),
        room_to,
        alarm_armed,
    })
}

fn allow_wait_exit(
    goal: ShortcutGoalMode,
    door_oid: i32,
    door_is_warp: bool,
    warps_empty: bool,
    has_solids_or_hazards: bool,
) -> bool {
    if !warps_empty || !door_is_warp {
        return false;
    }
    match goal {
        ShortcutGoalMode::SpecificObject(oid) => oid == door_oid,
        ShortcutGoalMode::Auto => !has_solids_or_hazards,
        _ => false,
    }
}

struct Node {
    snap: Rc<FastSearchSnapshot>,
    path: Vec<u16>,
    held: u16,
    saw_boss: bool,
    active_boss: Option<i32>,
    active_boss_max: i32,
    completed_hp: i32,
    to: Option<i32>,
    floor_y: f64,
    bucket: (i32, i32, i32),
    rank: i64,
}

pub(super) struct CombatBrute {
    from: i32,
    next_order_room: Option<i32>,
    destination_field: usize,
    door: i32,
    damage_field: usize,
    max_field: usize,
    invuln_field: Option<usize>,
    arena_left: f64,
    arena_right: f64,
    frontier: Vec<Node>,
    next: Vec<Node>,
    action: usize,
    parent: usize,
    reserves: std::collections::VecDeque<Vec<Node>>,
    fine_until: usize,
    recoveries: usize,
    best_progress: i32,
    last_improved: usize,
}

pub(super) struct WaitExitBrute {
    from: i32,
    to: Option<i32>,
    door: i32,
    destination_field: Option<usize>,
    snap: Rc<FastSearchSnapshot>,
    path: Vec<u16>,
    held: u16,
    door_seen: bool,
    stuck_frames: usize,
    last_x: f64,
}
/// Local, tick-sliced native input search for a destructible behind phased
/// shutters. The goal is the disappearance of a particular original instance,
/// not an approximate player location or a timer we infer from the artwork.
pub(super) fn barrier_present(g:&Game,oid:i32,iid:i32)->bool{
    let mut it=g.room.instance_list.iter_by_identity(oid);
    while let Some(h)=it.next(&g.room.instance_list){if g.room.instance_list.get(h).id.get()==iid{return true;}}
    false
}
#[path="brick_tunnel.rs"]
mod brick_tunnel;
#[path="orbit_brute.rs"]
mod orbit_brute;
pub(super) enum NativeBrute{Orbit(orbit_brute::Orbit),Boss(CombatBrute),Barrier(BarrierBrute),Tunnel(brick_tunnel::Tunnel),WaitExit(WaitExitBrute)}
impl NativeBrute{
    pub(super) fn detect(g:&Game,goal:ShortcutGoalMode,snap:Rc<FastSearchSnapshot>,held:u16, start:(f64,f64), shoot:bool,a:&RoomAnalysis)->Option<Self>{
        if let Some(t)=orbit_brute::Orbit::detect(g,goal,Rc::clone(&snap),held,a){return Some(Self::Orbit(t));}
        if shoot {
            if let Some(t)=brick_tunnel::Tunnel::detect(g,goal,Rc::clone(&snap),held,start){return Some(Self::Tunnel(t));}
        }
        if let ShortcutGoalMode::ShotBarrier{room_id,oid,iid,bbox,station}=goal{
            if room_id!=g.room.id{return None;}
            let bullet=g.assets.objects.iter().position(|o|o.as_ref().is_some_and(|o|o.name.decode(g.encoding).eq_ignore_ascii_case("bullet")))? as i32;
            let outward=(station[0]-(bbox[0]+bbox[2])/2).signum();
            let mut floors=Vec::new();let mut it=g.room.instance_list.iter_by_drawing();
            while let Some(h)=it.next(&g.room.instance_list){
                let i=g.room.instance_list.get(h);
                if !i.solid.get() || !g.assets.objects.get_asset(i.object_index.get()).is_some_and(|o|o.name.decode(g.encoding).eq_ignore_ascii_case("block")){continue;}
                let mask=if i.mask_index.get()>=0{i.mask_index.get()}else{i.sprite_index.get()};
                let Some([l,t,r,_])=compute_gm8_bbox_i32(i,g.assets.sprites.get_asset(mask).map(|s|s.as_ref()))else{continue;};
                if r-l<27 || !(35..=166).contains(&(t-station[1])){continue;}
                let px=(station[0]+outward*65).clamp(l+12,r-12);let dx=outward*(px-station[0]);
                if (30..=130).contains(&dx){floors.push(((dx-65).abs()+(t-station[1]-105).abs(),px,t));}
            }
            let perch=floors.into_iter().min().map(|(_,x,y)|(x,y));
            let original=ShotNode{snap,path:vec![],held,cell:(0,0,0,0,0),rank:0};
            return Some(Self::Barrier(BarrierBrute{room:room_id,oid,iid,bb:bbox,station,bullet,
                frontier:vec![original.clone()],next:Vec::new(),parent:0,action:0,
                original,perch,recovering:false,volley:None,volley_index:0}));
        }
        CombatBrute::detect(g,goal,Rc::clone(&snap),held,start)
            .map(Self::Boss)
            .or_else(|| WaitExitBrute::detect(g, goal, snap, held, start, a).map(Self::WaitExit))
    }
    pub(super) fn goal_label(&self, from: i32, to: i32) -> String {
        if to == from {
            return "Destructible barrier cleared".into();
        }
        match self {
            Self::Orbit(_) => format!("Orbit: {} -> {}", from, to),
            Self::Tunnel(_) => format!("Tunnel: {} -> {}", from, to),
            Self::Boss(_) => format!("Boss: {} -> {}", from, to),
            Self::Barrier(_) => "Destructible barrier cleared".into(),
            Self::WaitExit(_) => format!("Exit: {} -> {}", from, to),
        }
    }

    pub(super) fn notation(&self) -> &'static str {
        match self {
            Self::Orbit(_) => "Native orbit Bruteforcer",
            Self::Tunnel(_) => "Native tunnel Bruteforcer",
            Self::Boss(_) => "Native combat Bruteforcer",
            Self::Barrier(_) => "Native barrier Bruteforcer",
            Self::WaitExit(_) => "Native wait-exit Bruteforcer",
        }
    }

    pub(super) fn step(&mut self,g:&mut Game,a:&RoomAnalysis,c:&ObjectClassifier,v:&ShortcutVks,m:(i32,i32),sim:&mut u64,att:&mut usize)->CombatResult{
        match self{
            Self::Orbit(t)=>t.step(g,a,c,v,m,sim,att),
            Self::Tunnel(t)=>t.step(g,a,c,v,m,sim,att),
            Self::Boss(b)=>b.step(g,a,c,v,m,sim,att),
            Self::Barrier(b)=>b.step(g,a,c,v,m,sim,att),
            Self::WaitExit(w)=>w.step(g,a,c,v,m,sim,att),
        }
    }
}
#[derive(Clone)]
struct ShotNode{snap:Rc<FastSearchSnapshot>,path:Vec<u16>,held:u16,cell:(i32,i32,i32,i32,i32),rank:i64}
pub(super) struct BarrierBrute{
    room:i32,oid:i32,iid:i32,bb:[i32;4],station:[i32;2],bullet:i32,
    frontier:Vec<ShotNode>,next:Vec<ShotNode>,parent:usize,action:usize,
    original:ShotNode,perch:Option<(i32,i32)>,recovering:bool,volley:Option<ShotNode>,volley_index:usize,
}
impl BarrierBrute{
    fn step(&mut self,g:&mut Game,a:&RoomAnalysis,c:&ObjectClassifier,v:&ShortcutVks,m:(i32,i32),sim:&mut u64,att:&mut usize)->CombatResult{
        const WIDTH:usize=12;const SPAN:usize=8;const JUMPS:usize=8;const ACTIONS:usize=32;
        if self.volley.is_some(){return self.volley_step(g,a,c,v,m,sim,att);}
        if self.frontier.is_empty() || self.frontier[self.parent].path.len()>=if self.recovering{160}else{600}{
            if self.recovering || self.perch.is_none(){return CombatResult::Exhausted;}
            self.recovering=true;self.frontier=vec![self.original.clone()];self.next.clear();self.parent=0;self.action=0;
            #[cfg(test)]println!("NATIVE SHOOTABLE RELOAD: seeking real perch {:?}",self.perch);
        }
        let n=&self.frontier[self.parent];
        n.snap.restore(g);
        let mut held=n.held;let dir=if self.bb[0]<self.station[0]{MASK_LEFT}else{MASK_RIGHT};
        let off=if dir==MASK_LEFT{MASK_RIGHT}else{MASK_LEFT};
        let want_right=dir==MASK_RIGHT;
        let mut seq=vec![]; let mut live=true;
        for t in 0..SPAN{
            let Some((pid,_,x,y,_,_))=inspect_player_basic(g,c)else{live=false;break;};
            let facing_right=g.room.instance_list.get_by_instid(pid)
                .map_or(true,|h|g.room.instance_list.get(h).image_xscale.get().into_inner()>=0.0);
            let mut k=match self.action/JUMPS{
                0=>{
                    // Hold station x and aim at target without drifting into adjacent hazards.
                    let dx=f64::from(self.station[0])-x;
                    if dx.abs()>4.0{
                        if dx>0.0{MASK_RIGHT}else{MASK_LEFT}
                    }else if facing_right!=want_right{
                        dir
                    }else{
                        0
                    }
                },
                1=>if t==0{dir}else{0},
                2=>dir,
                _=>if (x-self.station[0] as f64).abs()>34. && t>=4{dir}else{off},
            };
            if self.recovering{
                let dx=f64::from(self.perch.unwrap().0)-x;
                k=match self.action/JUMPS{
                    0|1=>if dx.abs()<3.{0}else if dx>0.{MASK_RIGHT}else{MASK_LEFT},
                    2=>if t<4 && dx.abs()>3.{if dx>0.{MASK_RIGHT}else{MASK_LEFT}}else{0},
                    _=>0,
                }
            }
            let j=self.action%JUMPS;
            if j==1 && t==0{k|=MASK_JUMP_TAP;}
            if j==2 && t<5{k|=MASK_JUMP;}
            if j==3 && t==3{k|=MASK_JUMP_TAP;}
            if j==4 && t>=4{k|=MASK_JUMP;}
            if j==5 && (t==0 || t==5){k|=MASK_JUMP_REPRESS;}
            if j==6{k|=MASK_JUMP;}
            if j==7{k|=if t==0{MASK_JUMP_REPRESS}else{MASK_JUMP};}
            if y>=f64::from(self.bb[1]-2) && y<=f64::from(self.bb[3]+2) && k&off==0{
                k|=MASK_SHOOT_TAP;
            }
            let (f,nh)=build_frame_from_mask(held,k,v,m);held=nh;seq.push(k);*sim+=1;
            if !step_sim_frame(g,&f) || g.room.id!=self.room || has_death_obj_only(g,&a.death_obj_flags) || inspect_player_basic(g,c).is_none(){
                live=false;break;
            }
            if self.recovering{
                let (px,top)=self.perch.unwrap();
                if let Some((_,_,xx,yy,_,vy))=inspect_player_basic(g,c){
                    if (xx-f64::from(px)).abs()<10. && (yy-f64::from(top-a.player_bbox_rel[3]-1)).abs()<1.25 && vy.abs()<0.8{
                        let mut path=n.path.clone();path.extend(seq);
                        self.volley=Some(ShotNode{snap:Rc::new(FastSearchSnapshot::capture(g)),path,held,rank:0,cell:(0,0,0,0,0)});
                        #[cfg(test)]println!("NATIVE SHOOTABLE RESTED: {},{}",xx,yy);
                        return CombatResult::Searching;
                    }
                }
            }
            if !barrier_present(g,self.oid,self.iid) && frontier_has_continuation(g,a,v,m){
                // First impact is not a solution if the player is already in
                // an inescapable fall. Keep exploring until an actual safe
                // continuation exists in the cleared scene.
                let mut path=n.path.clone();path.extend(seq);
                #[cfg(test)]println!("NATIVE SHOOTABLE CLEARED iid={} input={} branches={}",self.iid,path.len(),att);
                return CombatResult::Cleared(path,self.room);
            }
        }
        *att+=1;
        if live{
            if let Some((_,_,x,y,_,vy))=inspect_player_basic(g,c){
                let tx=(self.bb[0]+self.bb[2])/2;let side=if dir==MASK_LEFT{1}else{-1};
                let mut hit=0;let mut alive_row=0;
                let mut it=g.room.instance_list.iter_by_identity(self.oid);
                while let Some(h)=it.next(&g.room.instance_list){let o=g.room.instance_list.get(h);
                    let ox=o.x.get().to_i32();let oy=o.y.get().to_i32();
                    if (self.bb[1]..=self.bb[3]).contains(&oy) && (ox-tx)*side>=0 && (ox-self.station[0])*side<=0{alive_row+=1;}
                }
                let mut it=g.room.instance_list.iter_by_identity(self.bullet);
                while let Some(h)=it.next(&g.room.instance_list){let i=g.room.instance_list.get(h);
                    let bx=i.x.get().to_i32();let by=i.y.get().to_i32();
                    if (self.bb[1]..=self.bb[3]).contains(&by) && (bx-tx)*side>=-8 && i.hspeed.get().to_i32()*side<0{
                        hit=hit.max((560-(bx-tx).abs()).max(0));
                    }
                }
                let outside=(x-self.station[0] as f64).abs() as i32;
                let dy=(y-y.clamp(self.bb[1] as f64,self.bb[3] as f64)).abs() as i32;
                let rank=if self.recovering{
                    let (px,top)=self.perch.unwrap();-(3.*(x-f64::from(px)).abs()+(y-f64::from(top-a.player_bbox_rel[3]-1)).abs()) as i64
                }else{-i64::from(alive_row)*8000+i64::from(hit)*3-i64::from(dy.min(200))*2-i64::from(outside)};
                let vy_dir=if vy < -0.5 {-1} else if vy > 0.5 {1} else {0};
                let cell=(x as i32/12,y as i32/12,vy_dir,hit/24,alive_row);
                let same=self.next.iter().position(|n|n.cell==cell);
                if same.map_or(self.next.len()<WIDTH || self.next.last().is_some_and(|p|p.rank<rank),|i|self.next[i].rank<rank){
                    let mut path=n.path.clone();path.extend(seq);
                    let p=ShotNode{snap:Rc::new(FastSearchSnapshot::capture(g)),path,held,rank,cell};
                    if let Some(i)=same{self.next[i]=p;}else{self.next.push(p);}
                    self.next.sort_by_key(|p|std::cmp::Reverse(p.rank));self.next.truncate(WIDTH);
                }
            }
        }
        self.action+=1;if self.action==ACTIONS{self.action=0;self.parent+=1;}
        if self.parent==self.frontier.len(){self.parent=0;self.frontier=std::mem::take(&mut self.next);
            #[cfg(test)]if let Some(n)=self.frontier.first().filter(|n|n.path.len()%64==0){
                println!("NATIVE SHUTTER SEARCH: {} inputs={}, cell={:?}",self.iid,n.path.len(),n.cell);
            }
        }
        CombatResult::Searching
    }

    fn row_count(&self,g:&Game)->usize{
        let tx=(self.bb[0]+self.bb[2])/2;let side=(self.station[0]-tx).signum();
        let mut count=0;let mut it=g.room.instance_list.iter_by_identity(self.oid);
        while let Some(h)=it.next(&g.room.instance_list){let o=g.room.instance_list.get(h);
            let x=o.x.get().to_i32();let y=o.y.get().to_i32();
            if (self.bb[1]..=self.bb[3]).contains(&y) && (x-tx)*side>=0 && (x-self.station[0])*side<=0{count+=1;}
        }
        count
    }
    fn volley_step(&mut self,g:&mut Game,a:&RoomAnalysis,c:&ObjectClassifier,v:&ShortcutVks,m:(i32,i32),sim:&mut u64,att:&mut usize)->CombatResult{
        if self.volley_index>=440{return CombatResult::Exhausted;}
        let n=self.volley.as_ref().unwrap();
        n.snap.restore(g);let count=self.row_count(g);
        let turn=if self.bb[0]<self.station[0]{-1}else{1};let face=if turn<0{MASK_LEFT}else{MASK_RIGHT};
        let j=self.volley_index;self.volley_index+=1;*att+=1;
        // Sweep take-off time relative to the *actual* running shutter clocks.
        // On a successful return retain a newly opened near brick for the next run.
        let delay=(j*19)%110;
        let second=[13,16,19,22,25][(j/11)%5];let back=[32,35,39,43][(j/37)%4];
        let (px,top)=self.perch.unwrap();let mut held=n.held;let mut seq=Vec::new();
        for t in 0..delay+105{
            let Some((_,_,x,y,_,_))=inspect_player_basic(g,c)else{break;};
            let mut k=0;
            if t>=delay{
                let f=t-delay;
                let dst=if f<back{self.station[0]}else{px};
                if (x-f64::from(dst)).abs()>2.5{k=if x<f64::from(dst){MASK_RIGHT}else{MASK_LEFT};}
                if f<second-1 || (second..second+18).contains(&f){k|=MASK_JUMP;}
                if f<back && (self.bb[1]-3..=self.bb[3]+3).contains(&(y as i32)){
                    k=(k&!(MASK_RIGHT|MASK_LEFT))|face|MASK_SHOOT_TAP;
                }
            }
            let (fr,nh)=build_frame_from_mask(held,k,v,m);held=nh;seq.push(k);*sim+=1;
            if !step_sim_frame(g,&fr) || g.room.id!=self.room || has_death_obj_only(g,&a.death_obj_flags){break;}
            let Some((_,_,xx,yy,_,vy))=inspect_player_basic(g,c)else{break;};
            if !barrier_present(g,self.oid,self.iid) && frontier_has_continuation(g,a,v,m){
                let mut path=n.path.clone();path.extend(seq);
                #[cfg(test)]println!("NATIVE VOLLEY CLEARED iid={} delay={} total={}",self.iid,delay,path.len());
                return CombatResult::Cleared(path,self.room);
            }
            if t>=delay+back && (xx-f64::from(px)).abs()<10. && (yy-f64::from(top-a.player_bbox_rel[3]-1)).abs()<1.25 && vy.abs()<0.8{
                if self.row_count(g)<count{
                    let mut path=n.path.clone();path.extend(seq);
                    self.volley=Some(ShotNode{snap:Rc::new(FastSearchSnapshot::capture(g)),path,held,rank:0,cell:(0,0,0,0,0)});self.volley_index=0;
                    #[cfg(test)]println!("NATIVE VOLLEY RELOAD: nearer obstruction removed");
                }
                break;
            }
        }
        CombatResult::Searching
    }
}

pub(super) enum CombatResult {
    Searching,
    Exhausted,
    Cleared(Vec<u16>, i32),
}

fn leaf_hazard_metrics(game: &Game, cls: &ObjectClassifier, px: f64, py: f64) -> (f64, f64) {
    let mut min_dist = 240.0_f64;
    let mut telegraph_pen = 0.0_f64;
    let mut it = game.room.instance_list.iter_by_drawing();
    while let Some(h) = it.next(&game.room.instance_list) {
        let inst = game.room.instance_list.get(h);
        let oid = inst.object_index.get();
        if cls.category_of(oid) != HitboxCategory::Hazard {
            continue;
        }
        if inst.image_xscale.get().into_inner().abs() < 0.05
            && inst.image_yscale.get().into_inner().abs() < 0.05
        {
            continue;
        }
        let mask = if inst.mask_index.get() >= 0 { inst.mask_index.get() } else { inst.sprite_index.get() };
        let Some([l, t, r, b]) = compute_gm8_bbox_i32(inst, game.assets.sprites.get_asset(mask).map(|s| s.as_ref())) else {
            continue;
        };
        let dx = if px < f64::from(l) {
            f64::from(l) - px
        } else if px > f64::from(r) {
            px - f64::from(r)
        } else {
            0.0
        };
        let dy = if py < f64::from(t) {
            f64::from(t) - py
        } else if py > f64::from(b) {
            py - f64::from(b)
        } else {
            0.0
        };
        let d = dx.hypot(dy);
        if d < min_dist {
            min_dist = d;
        }
        // Stationary hazard emerging below the floor (e.g. rising floor spike warning):
        // discourage standing inside its horizontal footprint before it erupts.
        let spd = inst.hspeed.get().into_inner().hypot(inst.vspeed.get().into_inner());
        if spd < 0.1 && f64::from(t) > py - 12.0 && f64::from(t) - py <= 88.0 {
            let pad = 7.0;
            if px >= f64::from(l) - pad && px <= f64::from(r) + pad {
                let to_left = (px - (f64::from(l) - pad)).max(0.0);
                let to_right = ((f64::from(r) + pad) - px).max(0.0);
                let depth_inside = to_left.min(to_right) + 12.0;
                telegraph_pen = telegraph_pen.max(depth_inside * 12.0);
            }
        }
    }
    (min_dist, telegraph_pen)
}

fn jump_mask_for_step(j_mode: usize, t: usize, fine: bool, jump_held: bool) -> u16 {
    if fine {
        // 16-frame fine horizon: supports continuing a jump, fresh jumps, and mid-air double-jump represses.
        match j_mode {
            0 => 0,
            1 => MASK_JUMP,
            2 => {
                if t == 0 {
                    if jump_held { MASK_JUMP_REPRESS } else { MASK_JUMP }
                } else if t < 5 {
                    MASK_JUMP
                } else {
                    0
                }
            },
            3 => {
                if t == 0 {
                    if jump_held { MASK_JUMP_REPRESS } else { MASK_JUMP }
                } else if t < 12 {
                    MASK_JUMP
                } else {
                    0
                }
            },
            4 => {
                if t == 4 {
                    if jump_held { MASK_JUMP_REPRESS } else { MASK_JUMP }
                } else if t > 4 {
                    MASK_JUMP
                } else {
                    0
                }
            },
            5 => {
                if t == 8 {
                    if jump_held { MASK_JUMP_REPRESS } else { MASK_JUMP }
                } else if t > 8 {
                    MASK_JUMP
                } else {
                    0
                }
            },
            6 => {
                if t == 0 {
                    if jump_held { MASK_JUMP_REPRESS } else { MASK_JUMP }
                } else if t < 7 {
                    MASK_JUMP
                } else if t == 8 {
                    MASK_JUMP_REPRESS
                } else if t > 8 {
                    MASK_JUMP
                } else {
                    0
                }
            },
            _ => {
                if t == 12 {
                    if jump_held { MASK_JUMP_REPRESS } else { MASK_JUMP }
                } else if t > 12 {
                    MASK_JUMP
                } else {
                    0
                }
            },
        }
    } else {
        // 48-frame coarse horizon: includes single hops, full jumps, and full double jumps.
        let active = match j_mode {
            0 => false,
            1 => t < 5,
            2 => t < 18,
            3 => t < 16 || (18..34).contains(&t),
            4 => t < 9 || (11..25).contains(&t),
            5 => (12..30).contains(&t),
            6 => (12..27).contains(&t) || (29..45).contains(&t),
            _ => (26..44).contains(&t),
        };
        if active {
            if t == 0 && jump_held { MASK_JUMP_REPRESS } else { MASK_JUMP }
        } else {
            0
        }
    }
}

fn phase_progress_value(
    has_door: bool,
    boss_hp: Option<(i32, i32)>,
    saw_boss: bool,
    completed_hp: i32,
) -> i32 {
    if has_door {
        completed_hp + 10_000
    } else if let Some((hp, max_hp)) = boss_hp {
        completed_hp + (max_hp - hp).max(0)
    } else if saw_boss {
        completed_hp
    } else {
        0
    }
}

impl WaitExitBrute {
    pub(super) fn detect(
        game: &Game,
        goal: ShortcutGoalMode,
        snap: Rc<FastSearchSnapshot>,
        held: u16,
        start: (f64, f64),
        analysis: &RoomAnalysis,
    ) -> Option<Self> {
        if !analysis.warps_and_exits.is_empty() {
            return None;
        }
        let door = match goal {
            ShortcutGoalMode::SpecificObject(oid) => oid,
            ShortcutGoalMode::Auto => game
                .assets
                .objects
                .iter()
                .position(|o| o.as_ref().is_some_and(|o| o.name.decode(game.encoding).eq_ignore_ascii_case("WarpDoor")))?
                as i32,
            _ => return None,
        };
        let door_is_warp = game
            .assets
            .objects
            .get_asset(door)
            .is_some_and(|o| o.name.decode(game.encoding).eq_ignore_ascii_case("WarpDoor"));
        let has_solids_or_hazards = !analysis.static_solids.is_empty()
            || analysis.moving_hazard_count > 0
            || analysis.hazard_density.iter().any(|&d| d != 0);
        if !allow_wait_exit(goal, door, door_is_warp, analysis.warps_and_exits.is_empty(), has_solids_or_hazards) {
            return None;
        }
        if inspect_door(game, game.room.id, door, None).is_some() {
            return None;
        }
        Some(Self {
            from: game.room.id,
            to: None,
            door,
            destination_field: game.compiler.find_field_id(b"roomTo"),
            snap,
            path: Vec::new(),
            held,
            door_seen: false,
            stuck_frames: 0,
            last_x: start.0,
        })
    }

    fn step(
        &mut self,
        game: &mut Game,
        analysis: &RoomAnalysis,
        cls: &ObjectClassifier,
        vks: &ShortcutVks,
        mouse: (i32, i32),
        simulated: &mut u64,
        attempts: &mut usize,
    ) -> CombatResult {
        if self.path.len() >= WAIT_EXIT_MAX_FRAMES {
            return CombatResult::Exhausted;
        }
        self.snap.restore(game);
        let mut h = self.held;
        for _ in 0..WAIT_EXIT_CHUNK {
            let Some((_, _, x, y, _, _)) = inspect_player_basic(game, cls) else {
                return CombatResult::Exhausted;
            };
            let door = inspect_door(game, self.from, self.door, self.destination_field);
            let mut mask = 0u16;
            if let Some(d) = door {
                if !self.door_seen {
                    self.door_seen = true;
                    #[cfg(test)]
                    println!(
                        "WAITEXIT {} door appeared at ({:.1},{:.1}) frame={} player=({:.1},{:.1})",
                        self.from,
                        d.x,
                        d.y,
                        self.path.len(),
                        x,
                        y
                    );
                }
                if let Some(target) = d.room_to {
                    self.to = Some(target);
                }
                if (d.x - x).abs() > 3.0 {
                    mask |= if d.x > x { MASK_RIGHT } else { MASK_LEFT };
                    if (x - self.last_x).abs() < 0.25 {
                        self.stuck_frames += 1;
                    } else {
                        self.stuck_frames = 0;
                    }
                    if self.stuck_frames >= 8 || d.y < y - 18.0 {
                        if (self.path.len() % 24) < 12 {
                            mask |= MASK_JUMP;
                        }
                    }
                } else {
                    self.stuck_frames = 0;
                    if d.y < y - 18.0 && (self.path.len() % 24) < 12 {
                        mask |= MASK_JUMP;
                    }
                }
                if (d.x - x).abs() <= 20.0 && (d.y - y).abs() <= 48.0 && self.path.len() % 16 == 1 && !d.alarm_armed {
                    mask |= MASK_UP;
                }
            }
            self.last_x = x;
            let (f, nh) = build_frame_from_mask(h, mask, vks, mouse);
            h = nh;
            self.path.push(mask);
            *simulated += 1;
            if !step_sim_frame(game, &f) || has_death_obj_only(game, &analysis.death_obj_flags) {
                return CombatResult::Exhausted;
            }
            if game.room.id != self.from {
                if self.to.map_or(true, |expected| game.room.id == expected)
                    && inspect_player_basic(game, cls).is_some()
                {
                    #[cfg(test)]
                    println!("WAITEXIT CLEARED {} -> {} inputs={}", self.from, game.room.id, self.path.len());
                    return CombatResult::Cleared(self.path.clone(), game.room.id);
                }
                return CombatResult::Exhausted;
            }
            if self.path.len() >= WAIT_EXIT_MAX_FRAMES {
                return CombatResult::Exhausted;
            }
        }
        *attempts += 1;
        self.held = h;
        self.snap = Rc::new(FastSearchSnapshot::capture(game));
        CombatResult::Searching
    }
}

impl CombatBrute {
    pub(super) fn detect(
        game: &Game,
        goal: ShortcutGoalMode,
        snap: Rc<FastSearchSnapshot>,
        held: u16,
        start: (f64, f64),
    ) -> Option<Self> {
        let find = |name: &str| {
            game.assets
                .objects
                .iter()
                .position(|o| o.as_ref().is_some_and(|o| o.name.decode(game.encoding).eq_ignore_ascii_case(name)))
                .map(|n| n as i32)
        };
        // An arena controller, not a particular room number or visible actor,
        // triggers this mode. The boss can spawn after the intro has finished.
        let mut controllers = game.room.instance_list.iter_by_drawing();
        let mut in_arena = false;
        while let Some(h) = controllers.next(&game.room.instance_list) {
            let i = game.room.instance_list.get(h);
            if let Some(o) = game.assets.objects.get_asset(i.object_index.get()) {
                let name = o.name.decode(game.encoding).to_ascii_lowercase();
                if name
                    .strip_prefix("boss")
                    .and_then(|s| s.strip_suffix("composer"))
                    .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
                {
                    in_arena = true;
                    break;
                }
            }
        }
        if !in_arena {
            return None;
        }
        let door = find("WarpDoor")?;
        if !matches!(goal, ShortcutGoalMode::Auto) && goal != ShortcutGoalMode::SpecificObject(door) {
            return None;
        }
        let damage_field = game.compiler.find_field_id(b"nowHP")?;
        let max_field = game.compiler.find_field_id(b"maxHP")?;
        let invuln_field = game.compiler.find_field_id(b"Damaging");
        // A stage list may contain unused or bonus rooms between the arena
        // and its real exit. Only the door that the game spawns knows where it leads.
        let destination_field = game.compiler.find_field_id(b"roomTo")?;
        let next_order_room = game
            .room_order
            .iter()
            .skip_while(|&&r| r != game.room.id)
            .nth(1)
            .copied();
        let (arena_left, arena_right) = game
            .room
            .views
            .iter()
            .find(|v| v.visible && v.source_w > 0 && v.source_h > 0)
            .map(|v| (f64::from(v.source_x), f64::from(v.source_x + v.source_w)))
            .unwrap_or((0.0, f64::from(game.room.width.max(1))));
        Some(Self {
            from: game.room.id,
            next_order_room,
            destination_field,
            door,
            damage_field,
            max_field,
            invuln_field,
            arena_left,
            arena_right,
            frontier: vec![Node {
                snap,
                path: vec![],
                held,
                saw_boss: false,
                active_boss: None,
                active_boss_max: 0,
                completed_hp: 0,
                to: None,
                floor_y: start.1,
                bucket: (0, 0, 0),
                rank: i64::MIN,
            }],
            next: vec![],
            action: 0,
            parent: 0,
            reserves: Default::default(),
            fine_until: 0,
            recoveries: 0,
            best_progress: 0,
            last_improved: 0,
        })
    }

    fn inspect_boss(&self, g: &Game, oid: i32) -> Option<BossInfo> {
        let h = g.room.instance_list.iter_by_identity(oid).next(&g.room.instance_list)?;
        let i = g.room.instance_list.get(h);
        let fields = i.fields.borrow();
        let hp = fields.get(&self.damage_field)?.get(0)?.as_real()?.to_i32();
        let max_hp = fields.get(&self.max_field)?.get(0)?.as_real()?.to_i32().max(1);
        let damaging = self
            .invuln_field
            .and_then(|fid| fields.get(&fid)?.get(0)?.as_real())
            .is_some_and(|v| v.into_inner() > 0.5);
        let tiny = i.image_xscale.get().into_inner().abs() < 0.05
            && i.image_yscale.get().into_inner().abs() < 0.05;
        let invuln = damaging || hp <= 0 || tiny || i.image_alpha.get().into_inner() < 0.75;
        let x = i.x.get().into_inner();
        let y = i.y.get().into_inner();
        let mask = if i.mask_index.get() >= 0 { i.mask_index.get() } else { i.sprite_index.get() };
        let (bbox_top, bbox_bot) = compute_gm8_bbox_i32(i, g.assets.sprites.get_asset(mask).map(|s| s.as_ref()))
            .map(|[_, t, _, b]| (f64::from(t), f64::from(b)))
            .unwrap_or((y - 32.0, y + 32.0));
        Some(BossInfo { oid, x, bbox_top, bbox_bot, hp, max_hp, invuln })
    }

    fn find_damageable(&self, g: &Game, exclude_oid: Option<i32>, require_alive: bool) -> Option<BossInfo> {
        let mut fallback = None;
        let mut iter = g.room.instance_list.iter_by_drawing();
        while let Some(h) = iter.next(&g.room.instance_list) {
            let i = g.room.instance_list.get(h);
            let oid = i.object_index.get();
            if Some(oid) == exclude_oid {
                continue;
            }
            let f = i.fields.borrow();
            let val = |k| f.get(&k)?.get(0)?.as_real().map(|n| n.to_i32());
            if let (Some(left), Some(total)) = (val(self.damage_field), val(self.max_field)) {
                if total > 0 && (0..=total).contains(&left) {
                    drop(f);
                    if let Some(info) = self.inspect_boss(g, oid) {
                        if left > 0 {
                            return Some(info);
                        }
                        if !require_alive && fallback.is_none() {
                            fallback = Some(info);
                        }
                    }
                }
            }
        }
        fallback
    }

    fn track_boss(
        &self,
        g: &Game,
        active_boss: &mut Option<i32>,
        active_boss_max: &mut i32,
        completed_hp: &mut i32,
        seen: &mut bool,
    ) -> Option<BossInfo> {
        if let Some(cur_oid) = *active_boss {
            if let Some(info) = self.inspect_boss(g, cur_oid) {
                *active_boss_max = (*active_boss_max).max(info.max_hp);
                if info.hp <= 0 {
                    // Check if a subsequent boss phase has already spawned while this shell fades out.
                    if let Some(next_info) = self.find_damageable(g, Some(cur_oid), true) {
                        *completed_hp += (*active_boss_max).max(1) + 2;
                        *active_boss = Some(next_info.oid);
                        *active_boss_max = next_info.max_hp;
                        *seen = true;
                        return Some(next_info);
                    }
                }
                return Some(info);
            }
            // Previous boss phase finished and destroyed itself; bank its HP monotonically.
            *completed_hp += (*active_boss_max).max(1) + 1;
            *active_boss = None;
            *active_boss_max = 0;
        }
        if let Some(info) = self.find_damageable(g, None, *completed_hp > 0) {
            if *seen && *completed_hp > 0 {
                // Entering a new boss phase after an intermission advances progress strictly.
                *completed_hp += 1;
            }
            *active_boss = Some(info.oid);
            *active_boss_max = info.max_hp;
            *seen = true;
            return Some(info);
        }
        None
    }

    // One bounded input experiment per tick slice; candidates are retained only
    // after surviving native simulation, and the complete route is replayed by the caller.
    pub(super) fn step(
        &mut self,
        game: &mut Game,
        analysis: &RoomAnalysis,
        cls: &ObjectClassifier,
        vks: &ShortcutVks,
        mouse: (i32, i32),
        simulated: &mut u64,
        attempts: &mut usize,
    ) -> CombatResult {
        if self.frontier.is_empty() {
            return CombatResult::Exhausted;
        }
        let n = &self.frontier[self.parent];
        if spent_budget(n.path.len(), self.last_improved) {
            return CombatResult::Exhausted;
        }
        let action = self.action;
        let depth = n.path.len();
        let fine = depth < self.fine_until;
        let horizon = if fine { 16 } else { HORIZON };
        n.snap.restore(game);
        let mut h = n.held;
        let mut seen = n.saw_boss;
        let mut active_boss = n.active_boss;
        let mut active_boss_max = n.active_boss_max;
        let mut completed_hp = n.completed_hp;
        let mut node_to = n.to;
        let mut floor_y = n.floor_y;
        let mut inputs = Vec::with_capacity(horizon);
        let mut safe = true;
        let mut start_x = None;
        let arena_cx = (self.arena_left + self.arena_right) * 0.5;
        let h_mode = action / J_MODES;
        let j_mode = action % J_MODES;
        let step_dx = if fine { 24.0 } else { 48.0 };

        for t in 0..horizon {
            let Some((pid, _, x, y, _, vy)) = inspect_player_basic(game, cls) else {
                safe = false;
                break;
            };
            if vy.abs() < 0.25 && y > floor_y {
                floor_y = y;
            }
            let sx = *start_x.get_or_insert(x);
            let facing_right = game
                .room
                .instance_list
                .get_by_instid(pid)
                .map_or(true, |handle| game.room.instance_list.get(handle).image_xscale.get().into_inner() >= 0.0);

            let door = inspect_door(game, self.from, self.door, Some(self.destination_field));
            if let Some(target) = door.and_then(|d| d.room_to) {
                node_to = Some(target);
            }
            let boss = self.track_boss(game, &mut active_boss, &mut active_boss_max, &mut completed_hp, &mut seen);
            let jump_mask = jump_mask_for_step(j_mode, t, fine, (h & MASK_JUMP) != 0);
            let mut dir = 0u16;
            let mut mask = 0u16;

            if let Some(d) = door {
                if (d.x - x).abs() > 3.0 {
                    dir = if d.x > x { MASK_RIGHT } else { MASK_LEFT };
                }
                mask |= dir | if d.y < y - 18.0 { jump_mask } else { 0 };
            } else {
                let ref_x = boss
                    .map(|b| b.x.clamp(self.arena_left, self.arena_right))
                    .unwrap_or(arena_cx);
                let open_sign = if ref_x < arena_cx { 1.0 } else { -1.0 };
                let left_pad = self.arena_left + 72.0;
                let right_pad = (self.arena_right - 72.0).max(left_pad);
                match h_mode {
                    0 => {
                        // Hold x, turning to face the active boss so shots connect.
                        if let Some(b) = boss {
                            let want_right = b.x > x;
                            if (b.x - x).abs() > 8.0 && facing_right != want_right {
                                dir = if want_right { MASK_RIGHT } else { MASK_LEFT };
                            }
                        }
                    },
                    5 => dir = MASK_LEFT,
                    6 => dir = MASK_RIGHT,
                    _ => {
                        let target = match h_mode {
                            1 => (ref_x + open_sign * 180.0).clamp(left_pad, right_pad),
                            2 => (ref_x + open_sign * 300.0).clamp(left_pad, right_pad),
                            3 => (sx - step_dx).max(self.arena_left + 16.0),
                            4 => (sx + step_dx).min(self.arena_right - 16.0),
                            _ => arena_cx,
                        };
                        if (target - x).abs() > 3.0 {
                            dir = if target > x { MASK_RIGHT } else { MASK_LEFT };
                        } else if let Some(b) = boss {
                            let want_right = b.x > x;
                            if (b.x - x).abs() > 8.0 && facing_right != want_right {
                                dir = if want_right { MASK_RIGHT } else { MASK_LEFT };
                            }
                        }
                    },
                }
                mask |= dir | jump_mask;
            }
            if boss.is_some() && t % 3 == 1 {
                mask |= MASK_SHOOT_TAP;
            }
            // The door's collision event arms a ten-frame countdown. A second Up
            // before expiry restarts it, so do not interact again while it is armed.
            if let Some(d) = door {
                if t % 24 == 1 && !d.alarm_armed {
                    mask |= MASK_UP;
                }
            }
            let (f, nh) = build_frame_from_mask(h, mask, vks, mouse);
            h = nh;
            inputs.push(mask);
            *simulated += 1;
            if !step_sim_frame(game, &f) || has_death_obj_only(game, &analysis.death_obj_flags) {
                safe = false;
                break;
            }
            if game.room.id != self.from {
                let expected_ok = match node_to {
                    Some(target) => game.room.id == target,
                    None => seen && (completed_hp > 0 || self.next_order_room == Some(game.room.id)),
                };
                if expected_ok && inspect_player_basic(game, cls).is_some() {
                    let mut path = n.path.clone();
                    path.extend(inputs);
                    #[cfg(test)]
                    println!(
                        "COMBAT CLEARED {} -> {} inputs={} branches={} progress={}",
                        self.from, game.room.id, path.len(), attempts, completed_hp
                    );
                    return CombatResult::Cleared(path, game.room.id);
                }
                safe = false;
                break;
            }
        }
        *attempts += 1;
        if safe {
            if let Some((_, _, x, y, _, vy)) = inspect_player_basic(game, cls) {
                if vy.abs() < 0.25 && y > floor_y {
                    floor_y = y;
                }
                let boss = self.track_boss(game, &mut active_boss, &mut active_boss_max, &mut completed_hp, &mut seen);
                let door = inspect_door(game, self.from, self.door, Some(self.destination_field));
                if let Some(target) = door.and_then(|d| d.room_to) {
                    node_to = Some(target);
                }
                let progress = phase_progress_value(
                    door.is_some(),
                    boss.map(|b| (b.hp, b.max_hp)),
                    seen,
                    completed_hp,
                );
                let mut rank = i64::from(progress) * 10_000;
                if let Some(d) = door {
                    rank -= ((d.x - x).abs() + (d.y - y).abs()) as i64;
                } else {
                    let (min_haz, telegraph_pen) = leaf_hazard_metrics(game, cls, x, y);
                    rank += (min_haz.min(180.0) * 3.0) as i64;
                    rank -= telegraph_pen as i64;
                    // Discourage getting pinned against arena walls unless dodging.
                    let left_wall_dist = (x - self.arena_left).max(0.0);
                    let right_wall_dist = (self.arena_right - x).max(0.0);
                    let wall_margin = left_wall_dist.min(right_wall_dist);
                    if wall_margin < 64.0 {
                        rank -= ((64.0 - wall_margin) * 6.0) as i64;
                    }
                    if let Some(b) = boss {
                        let bx = b.x.clamp(self.arena_left, self.arena_right);
                        let open_sign = if bx < arena_cx { 1.0 } else { -1.0 };
                        let left_pad = self.arena_left + 72.0;
                        let right_pad = (self.arena_right - 72.0).max(left_pad);
                        let ideal_x = (bx + open_sign * 200.0).clamp(left_pad, right_pad);
                        let boss_reachable = b.bbox_bot >= floor_y - 175.0;
                        if !b.invuln && boss_reachable {
                            let dy_box = if y < b.bbox_top {
                                b.bbox_top - y
                            } else if y > b.bbox_bot {
                                y - b.bbox_bot
                            } else {
                                0.0
                            };
                            rank -= ((ideal_x - x).abs() * 0.6 + dy_box * 1.4) as i64;
                        } else {
                            // While boss is invulnerable or out of vertical firing range, stay in open space.
                            let safe_x = (arena_cx * 0.5 + ideal_x * 0.5).clamp(left_pad, right_pad);
                            rank -= ((safe_x - x).abs() * 0.45) as i64;
                        }
                    } else {
                        rank -= ((arena_cx - x).abs() * 0.4) as i64;
                    }
                }
                let bucket = ((x / 48.0) as i32, (y / 48.0) as i32, progress);
                let same = self.next.iter().position(|e| e.bucket == bucket);
                let replace = same.map_or(
                    self.next.len() < WIDTH + BACKUPS || self.next.last().is_some_and(|e| e.rank < rank),
                    |i| self.next[i].rank < rank,
                );
                if replace {
                    let mut path = n.path.clone();
                    path.extend(inputs);
                    let node = Node {
                        snap: Rc::new(FastSearchSnapshot::capture(game)),
                        path,
                        held: h,
                        saw_boss: seen,
                        active_boss,
                        active_boss_max,
                        completed_hp,
                        to: node_to,
                        floor_y,
                        bucket,
                        rank,
                    };
                    if let Some(i) = same {
                        self.next[i] = node;
                    } else {
                        self.next.push(node);
                    }
                    self.next.sort_by_key(|e| std::cmp::Reverse(e.rank));
                    self.next.truncate(WIDTH + BACKUPS);
                }
            }
        }
        self.action += 1;
        if self.action == ACTIONS {
            self.action = 0;
            self.parent += 1;
        }
        if self.parent == self.frontier.len() {
            self.parent = 0;
            if self.next.is_empty() && self.recoveries < MAX_RECOVERIES {
                // A 48-frame open-loop input macro may die on frame 20 even
                // though its first 16 frames provide a perfectly safe dodge.
                // Retry from the last native state, then alternative survivors.
                if !fine {
                    self.recoveries += 1;
                    self.fine_until = depth + 160;
                    #[cfg(test)]
                    println!("COMBAT SHORTEN at {depth} (rec={})", self.recoveries);
                    return CombatResult::Searching;
                }
                if let Some(alternatives) = self.reserves.pop_back() {
                    self.recoveries += 1;
                    self.fine_until = alternatives.first().map_or(depth, |n| n.path.len()) + 160;
                    self.frontier = alternatives;
                    #[cfg(test)]
                    println!(
                        "COMBAT BACKTRACK at {depth} -> {} (rec={})",
                        self.frontier.first().map_or(0, |n| n.path.len()),
                        self.recoveries
                    );
                    return CombatResult::Searching;
                }
            }
            if self.next.len() > WIDTH {
                self.reserves.push_back(self.next.split_off(WIDTH));
                if self.reserves.len() > BACKUP_LAYERS {
                    self.reserves.pop_front();
                }
            }
            self.frontier = std::mem::take(&mut self.next);
            if let Some(n) = self.frontier.first() {
                if n.bucket.2 > self.best_progress {
                    self.best_progress = n.bucket.2;
                    self.last_improved = n.path.len();
                }
            }
            #[cfg(test)]
            if let Some(n) = self.frontier.first() {
                println!(
                    "COMBAT {} inputs={} branches={} progress={} boss={:?} completed={} rec={} cell={:?}",
                    self.from,
                    n.path.len(),
                    attempts,
                    n.bucket.2,
                    n.active_boss,
                    n.completed_hp,
                    self.recoveries,
                    (n.bucket.0, n.bucket.1)
                );
            }
        }
        CombatResult::Searching
    }
}

#[test]
fn ongoing_native_boss_damage_extends_bounded_search() {
    assert!(!spent_budget(4096, 4096));
    assert!(!spent_budget(5952, 5504));
    assert!(spent_budget(4096, 2048));
    assert!(spent_budget(HARD_FRAMES, HARD_FRAMES));
}

#[test]
fn multi_phase_boss_progress_stays_strictly_monotonic() {
    // Intro -> Phase 1 (max 12) -> Intermission -> Phase 2 (max 20) -> Cutscene -> Door
    let mut seq = Vec::new();
    seq.push(phase_progress_value(false, None, false, 0)); // intro: 0
    for hp in (0..=12).rev() {
        seq.push(phase_progress_value(false, Some((hp, 12)), true, 0)); // 0..=12
    }
    let after_p1 = 12 + 1; // 13
    seq.push(phase_progress_value(false, None, true, after_p1)); // intermission: 13
    let start_p2 = after_p1 + 1; // 14
    for hp in (0..=20).rev() {
        seq.push(phase_progress_value(false, Some((hp, 20)), true, start_p2)); // 14..=34
    }
    let after_p2 = start_p2 + 20 + 1; // 35
    seq.push(phase_progress_value(false, None, true, after_p2)); // death cutscene: 35
    seq.push(phase_progress_value(true, None, true, after_p2)); // door: 10035
    assert!(seq.windows(2).all(|w| w[1] >= w[0]), "progress regressed: {seq:?}");
    assert!(seq[14] > seq[13], "intermission must advance past phase 1 death");
    assert!(seq[15] > seq[14], "phase 2 spawn must advance past intermission");
    assert!(seq[36] > seq[35], "phase 2 destruction must advance past 0 HP");
    assert!(seq[37] > seq[36], "door spawn must outrank cutscene");
}

#[test]
fn combat_double_jump_macro_represses_cleanly() {
    // Coarse mode pattern 3 must hold, release, and re-press for a true double jump.
    let mut presses = 0;
    let mut prev = false;
    for t in 0..HORIZON {
        let m = jump_mask_for_step(3, t, false, prev);
        let cur = (m & (MASK_JUMP | MASK_JUMP_REPRESS)) != 0;
        if (m & MASK_JUMP_REPRESS) != 0 || (cur && !prev) {
            presses += 1;
        }
        prev = cur;
    }
    assert_eq!(presses, 2, "coarse double-jump pattern must produce two distinct jump presses");
    // Fine mode pattern 6 must produce two presses even if Jump started held.
    let m0 = jump_mask_for_step(6, 0, true, true);
    let m8 = jump_mask_for_step(6, 8, true, true);
    assert_eq!(m0, MASK_JUMP_REPRESS);
    assert_eq!(m8, MASK_JUMP_REPRESS);
}

#[test]
fn wait_exit_auto_ignores_rooms_with_solids_or_hazards() {
    assert!(allow_wait_exit(ShortcutGoalMode::Auto, 765, true, true, false));
    assert!(!allow_wait_exit(ShortcutGoalMode::Auto, 765, true, true, true));
    assert!(!allow_wait_exit(ShortcutGoalMode::Auto, 765, true, false, false));
    assert!(!allow_wait_exit(ShortcutGoalMode::Auto, 765, false, true, false));
    assert!(allow_wait_exit(ShortcutGoalMode::SpecificObject(765), 765, true, true, true));
    assert!(!allow_wait_exit(ShortcutGoalMode::SpecificObject(999), 765, true, true, true));
}
