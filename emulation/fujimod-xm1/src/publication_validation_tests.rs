use super::*;
use publication::{Boundary,Coverage,Event,Lane,Origin,Side,Witness,WitnessId};
use fujimod_emulator::board::virtual_presentations::{Evidence,Event as VirtualEvent};
use fujimod_emulator_devices::bus::VirtualFrameBoundary;
use std::collections::VecDeque;

const DISPLAY:Lane=Lane::Publication{engine:0};
const CALLBACK:Lane=Lane::Callback{engine:0,queue:0};
const BOUND:u64=12;
#[derive(Clone,Copy,Eq,PartialEq,Debug)]
enum Action { Next, Confirm }
#[derive(Clone,Copy,Eq,PartialEq,Debug)]
struct Context { command:Action, enabled:bool }
#[derive(Clone,Copy,Eq,PartialEq,Debug)]
struct Frame { buffer:u8,rgb:[u8;3] }
#[derive(Clone,Copy,Eq,PartialEq,Debug)]
enum Work { Display(Frame),Callback(u8) }
#[derive(Clone,Copy,Eq,PartialEq,Debug)]
enum Effect { Present,Invoke(u8),Acknowledge }
type Row=Event<Action,Work,Work,Effects<Effect>,bool>;
type Observation=Witness<Action,Work,Work,Effects<Effect>,bool>;

struct DisplaySink { front:Frame, presentations:u64, rows:Vec<VirtualEvent>, effects:Vec<Effect> }
impl DisplaySink {
    fn new()->Self { Self{front:Frame{buffer:1,rgb:[0,0,0]},presentations:0,rows:Vec::new(),effects:Vec::new()} }
    fn select(&mut self,frame:Frame) { self.front=frame; }
    fn present(&mut self,tick:u64)->(u64,Effects<Effect>) {
        self.effects.push(Effect::Present);
        let sample=Sample::Rendered{width:1,height:1,rgb_bytes:3,rgb_sha256:crate::bridge::sha256(&self.front.rgb),
            frame_state_sha256:crate::bridge::sha256(&[self.front.buffer]),controller_state_sha256:crate::bridge::sha256(&[1])};
        self.presentations+=1;
        let sequence=self.presentations;
        self.rows.push(VirtualEvent{sequence,boundary:VirtualFrameBoundary{instance:0,model_frame:sequence as i64,due_tick:tick as i64},observed_tick:tick,sample:sample.clone()});
        (sequence,Effects{ordered:std::mem::take(&mut self.effects),rgb:Some(sample)})
    }
}
#[derive(Default)]
struct CallbackSink { effects:Vec<Effect>, pending:bool }
impl CallbackSink {
    fn invoke(&mut self,target:u8) { assert!(!self.pending); self.pending=true;self.effects.push(Effect::Invoke(target)); }
    fn complete(&mut self)->Effects<Effect> {
        assert!(self.pending);self.pending=false;self.effects.push(Effect::Acknowledge);
        Effects{ordered:std::mem::take(&mut self.effects),rgb:None}
    }
}
struct Producer {
    run_id:String,
    tick:u64,next:u64,ready:bool,
    actor:Vec<ActorEvent<Action,Context>>,actor_count:usize,
    rows:Vec<Observation>,publication_count:usize,
    pending:VecDeque<(u64,Frame)>,display:DisplaySink,callbacks:CallbackSink,
    links:Vec<RgbLink>,boundaries:Vec<Boundary>,input_ticks:Vec<u64>,lost:u64,
}
impl Producer {
    fn new(seed:u64)->Self {
        Self{run_id:format!("synthetic-{seed}"),tick:1,next:seed,ready:false,actor:Vec::new(),actor_count:0,rows:Vec::new(),publication_count:0,pending:VecDeque::new(),
            display:DisplaySink::new(),callbacks:CallbackSink::default(),links:Vec::new(),boundaries:Vec::new(),input_ticks:Vec::new(),lost:0}
    }
    fn id(&mut self)->u64 { self.next+=1;self.next }
    fn event(&mut self,event:Row) {
        let identity=WitnessId(self.id());self.publication_count+=1;
        self.rows.push(Witness{identity,tick:self.tick,event});
    }
    fn actor(&mut self,event:ActorEvent<Action,Context>) { self.actor_count+=1;self.actor.push(event); }
    fn receive(&mut self,action:Action)->Option<u64> {
        let receive=self.id();
        self.actor(ActorEvent::Received{id:receive,action});
        let decision=self.id();
        let context=Context{command:action,enabled:self.ready};
        self.actor(ActorEvent::Decided{id:decision,receive:Some(receive),decision:if self.ready{Decision::Dispatch}else{Decision::Reject},context});
        if self.ready { self.event(Event::Consumed{id:decision,input:action});self.input_ticks.push(self.tick); }
        self.actor(ActorEvent::Pumped{decision,visits:1,result:0});
        self.ready.then_some(decision)
    }
    fn pending_decision(&mut self,action:Action) {
        let decision=self.id();
        self.actor(ActorEvent::Decided{id:decision,receive:None,decision:Decision::Dispatch,context:Context{command:action,enabled:true}});
        self.actor(ActorEvent::Pumped{decision,visits:1,result:0});
    }
    fn offer(&mut self,action:u64,frame:Frame)->u64 {
        let id=self.id();self.pending.push_back((id,frame));
        self.event(Event::Offered{id,lane:DISPLAY,origin:Origin::ConsumedInput(action),content:Work::Display(frame)});id
    }
    fn sample(&mut self)->u64 {
        let selected=self.pending.pop_front();let id=self.id();
        let frame=selected.map_or(self.display.front,|(_,frame)|frame);
        let offer=selected.map(|(id,_)|id);
        self.event(Event::Sampled{id,lane:DISPLAY,origin:Origin::Autonomous(1),selected:offer,offered_work:Work::Display(frame)});
        if let Some(offer)=offer { self.display.select(frame);self.callback(offer,frame.buffer); }
        let (observation,effects)=self.display.present(self.tick);
        self.links.push(RgbLink{decision:id,observation});
        self.event(Event::Performed{sample:id,selected:offer,effects});
        if let Some(offer)=offer { self.event(Event::Completed{offer,completion:true}); }
        id
    }
    fn callback(&mut self,work:u64,target:u8) {
        let offer=self.id();
        self.event(Event::Offered{id:offer,lane:CALLBACK,origin:Origin::Work(work),content:Work::Callback(target)});
        let sample=self.id();
        self.event(Event::Sampled{id:sample,lane:CALLBACK,origin:Origin::Work(work),selected:Some(offer),offered_work:Work::Callback(target)});
        self.callbacks.invoke(target);
        let effects=self.callbacks.complete();
        self.event(Event::Performed{sample,selected:Some(offer),effects});
        self.event(Event::Completed{offer,completion:true});
    }
    fn evidence(&self)->virtual_rgb::Observation {
        Ok(Some(virtual_rgb::BoundPresentation{timing:"synthetic-clock".into(),scanout:"synthetic-display".into(),evidence:Evidence{
            schema:1,timing_node:0,scanout_node:1,start_tick:0,end_tick:60,capacity:16,
            observed:self.display.presentations,omitted:0,invalidated:None,events:self.display.rows.clone(),
        }}))
    }
    fn run<'a>(&'a self,rgb:Option<&'a virtual_rgb::Observation>)->Run<'a,Action,Work,Work,Effect,bool,Context> {
        Run{backend:"independent-synthetic-display-v1",scenario:"two-offers-same-buffer",run:&self.run_id,complete:true,lost:self.lost,
            actor_count:self.actor_count,publication_count:self.publication_count,actor:Some(&self.actor),
            publication:Some(publication::Trace{coverage:Coverage::Complete,events:&self.rows,boundaries:&self.boundaries}),
            rgb:rgb.map(|observation|VirtualEvidence{observation,links:&self.links,end_tick:60,input_ticks:&self.input_ticks})}
    }
}
#[derive(Default)]
struct Options { offset:u64,after_sample:bool,b_before_presentation:bool,b_tied:bool,hold:u64,extra_refresh:bool,reuse_pixels:bool,no_second_offer:bool }
fn route(seed:u64,o:Options)->Producer {
    let mut p=Producer::new(seed);
    assert!(p.receive(Action::Next).is_none());
    p.ready=true;p.tick=2+o.offset;
    let a=p.receive(Action::Next).unwrap();
    p.tick+=1;
    let first=Frame{buffer:1,rgb:[1,2,3]};
    let early_sample=o.after_sample.then(||{let sample=p.sample();p.tick+=1;sample});
    let offer=p.offer(a,first);
    p.tick+=1+o.hold;
    let mut b=o.b_before_presentation.then(||{let b=p.receive(Action::Confirm).unwrap();if !o.b_tied {p.tick+=1;}b});
    let selected=p.sample();
    if o.b_tied && b.is_none() {b=p.receive(Action::Confirm);}
    p.boundaries.push(Boundary{side:if o.after_sample{Side::AfterSample}else{Side::BeforeSample},offer,sample:early_sample.unwrap_or(selected)});
    p.tick+=2;
    let b=b.unwrap_or_else(||p.receive(Action::Confirm).unwrap());
    p.tick+=1;p.sample();
    if o.extra_refresh {p.tick+=1;p.sample();}
    p.tick+=2;
    if !o.no_second_offer {p.offer(b,Frame{buffer:1,rgb:if o.reuse_pixels{first.rgb}else{[4,5,6]}});}
    p.tick+=2;p.sample();p.tick+=2;p.sample();
    p.pending_decision(Action::Confirm);
    p
}
fn reference()->Producer { route(0,Options::default()) }
fn compare_runs(a:&Producer,b:&Producer)->Admission {
    let (left,right)=(a.evidence(),b.evidence());
    compare(&a.run(Some(&left)),&b.run(Some(&right)),BOUND)
}
fn compare_without_rgb(a:&Producer,b:&Producer)->Admission { compare(&a.run(None),&b.run(None),BOUND) }

#[test]
fn producer_consumes_one_of_two_samples_and_distinguishes_two_offers_of_same_buffer() {
    for after_sample in [false,true] {
        let (a,b)=(route(0,Options{after_sample,..Options::default()}),route(100,Options{after_sample,offset:1,..Options::default()}));
        let result=compare_runs(&a,&b);
        assert!(result.equal(),"{result:?}");
        let Admission::Compared{publication:publication::Verdict::Equal{reference_timing,..},..}=result else{unreachable!()};
        assert_eq!(reference_timing.iter().filter(|row|row.position.lane==DISPLAY).count(),2);
        assert_ne!(a.display.rows.first().unwrap().sample,a.display.rows.last().unwrap().sample);
    }
    let b=route(100,Options{after_sample:true,..Options::default()});
    assert!(matches!(compare_runs(&reference(),&b),Admission::PublicationRefused{publication:publication::Verdict::Refused{finding:publication::Finding::BoundaryMismatch,..}}));
}
#[test]
fn accepted_a_b_order_relative_to_presentation_is_observed_not_matched_by_offer_index() {
    let (a,b)=(reference(),route(100,Options{b_before_presentation:true,..Options::default()}));
    assert!(matches!(compare_without_rgb(&a,&b),Admission::Refused{reason:"cross-lane action/offer/decision/effect/completion order differs"}));
    let (a,b)=(route(0,Options{b_tied:true,..Options::default()}),route(100,Options{b_before_presentation:true,b_tied:true,..Options::default()}));
    assert_eq!(a.input_ticks[1],a.display.rows[0].observed_tick);
    assert_eq!(b.input_ticks[1],b.display.rows[0].observed_tick);
    assert!(matches!(compare_without_rgb(&a,&b),Admission::Refused{reason:"cross-lane action/offer/decision/effect/completion order differs"}));
    let mut b=route(100,Options::default());
    if let ActorEvent::Decided{context,..}=b.actor.iter_mut().rev().find(|row|matches!(row,ActorEvent::Decided{receive:None,..})).unwrap(){context.command=Action::Next;}
    assert!(matches!(compare_without_rgb(&a,&b),Admission::Refused{reason:"actor receives, decisions or pump effects differ"}));
}
#[test]
fn incomplete_missing_and_unbound_actor_and_offer_evidence_refuse() {
    let (a,b)=(reference(),route(100,Options::default()));let (x,y)=(a.evidence(),b.evidence());
    let left=a.run(Some(&x));
    let mut right=b.run(Some(&y));right.publication=None;
    assert!(matches!(compare(&left,&right,BOUND),Admission::NotObservable{..}));
    let mut right=b.run(Some(&y));right.actor=None;
    assert!(matches!(compare(&left,&right,BOUND),Admission::NotObservable{..}));
    let mut right=b.run(Some(&y));right.publication.as_mut().unwrap().coverage=Coverage::Missing(&[publication::MissingWitness::Completion]);
    assert!(matches!(compare(&left,&right,BOUND),Admission::NotObservable{..}));
    let mut right=b.run(Some(&y));right.complete=false;
    assert!(!compare(&left,&right,BOUND).equal());
    let mut right=b.run(Some(&y));right.run=left.run;assert!(!compare(&left,&right,BOUND).equal());
    right.run=&b.run_id;right.backend="different";assert!(!compare(&left,&right,BOUND).equal());
    let mut b=b;b.lost=1;assert!(!compare_runs(&a,&b).equal());b.lost=0;
    b.actor.pop();assert!(matches!(compare_runs(&a,&b),Admission::Refused{reason:"producer event coverage differs"}));
}
#[test]
fn refused_receive_and_pump_cannot_manufacture_consumed_actions() {
    let (a,mut b)=(reference(),route(100,Options::default()));
    let ActorEvent::Decided{id,..}=b.actor[1] else{unreachable!()};
    if let Event::Consumed{id:consumed,..}=&mut b.rows[0].event{*consumed=id;}else{unreachable!()}
    assert!(matches!(compare_runs(&a,&b),Admission::Refused{reason:"publication actions are not the independently consumed actions"}));
    let mut b=route(100,Options::default());b.actor[2]=ActorEvent::Pumped{decision:99,visits:1,result:0};
    assert!(!compare_runs(&a,&b).equal());
}
#[test]
fn missing_excess_late_and_wrong_callback_effects_refuse() {
    let a=reference();
    let callback=|row:&Observation|matches!(&row.event,Event::Performed{effects,..} if effects.ordered.contains(&Effect::Invoke(1)));
    for change in 0..4 {
        let mut b=route(100,Options::default());let index=b.rows.iter().position(callback).unwrap();
        match change {
            0=>{b.rows.remove(index);b.publication_count-=1;},
            1=>{b.rows.insert(index,b.rows[index].clone());b.publication_count+=1;},
            2=>{let row=b.rows.remove(index);b.rows.insert(index+1,row);},
            3=>{if let Event::Performed{effects,..}=&mut b.rows[index].event{effects.ordered[0]=Effect::Invoke(2);}},
            _=>unreachable!(),
        }
        assert!(!compare_runs(&a,&b).equal(),"callback control {change}");
    }
}
#[test]
fn erased_or_duplicate_offers_and_stale_or_wrongly_linked_pixels_refuse() {
    let a=reference();let mut b=route(100,Options::default());
    let index=b.rows.iter().position(|row|matches!(row.event,Event::Offered{lane:DISPLAY,..})).unwrap();
    let offer=b.rows.remove(index);
    assert!(matches!(compare_runs(&a,&b),Admission::Refused{reason:"producer event coverage differs"}));
    b.publication_count-=1;assert!(!compare_runs(&a,&b).equal());
    b.rows.insert(index,offer.clone());b.rows.insert(index,offer);b.publication_count+=2;assert!(!compare_runs(&a,&b).equal());
    let mut b=route(100,Options::default());b.display.rows[2].sample=b.display.rows[0].sample.clone();
    assert!(matches!(compare_runs(&a,&b),Admission::Refused{reason:"missing or unbound virtual RGB evidence"}));
    let mut b=route(100,Options::default());b.links.swap(0,1);b.links[0].observation=1;b.links[1].observation=2;
    assert!(!compare_runs(&a,&b).equal());
    let mut b=route(100,Options::default());b.display.rows.pop();assert!(!compare_runs(&a,&b).equal());
    let mut b=route(100,Options::default());b.input_ticks[1]+=1;assert!(!compare_runs(&a,&b).equal());
}
#[test]
fn effects_of_repeated_refresh_and_generation_are_not_deduplicated() {
    let a=reference();let b=route(100,Options{extra_refresh:true,..Options::default()});
    assert!(matches!(compare_without_rgb(&a,&b),Admission::Refused{reason:"cross-lane action/offer/decision/effect/completion order differs"}));
    let (a,b)=(route(0,Options{reuse_pixels:true,..Options::default()}),route(100,Options{reuse_pixels:true,..Options::default()}));
    assert!(compare_without_rgb(&a,&b).equal());
    let b=route(100,Options{reuse_pixels:true,no_second_offer:true,..Options::default()});
    assert!(!compare_without_rgb(&a,&b).equal());
}
#[test]
fn actual_offer_hold_is_bounded_even_if_both_roles_hold_equally_long() {
    let (a,b)=(route(0,Options{hold:BOUND,..Options::default()}),route(100,Options{hold:BOUND,..Options::default()}));
    assert!(matches!(compare_runs(&a,&b),Admission::Refused{reason:"offer hold exceeds declared bound"}));
}

#[test]
fn actor_projection_keeps_semantics_but_checks_local_release_return_identity() {
    use crate::application_observation::{MenuIdentity,SampleIndex};
    use crate::composed_catalog::{Core,Domain,Instructions};
    let context=CommandContext{command:1,argument:42,modifier:0,menu:MenuIdentity{node:0,id:Some(1),setting:Some(2),cursor:3,level:0}};
    let actor=|offset:u64,release:u64| {
        let index=|n|SampleIndex(offset+n);
        let row=|sample,observation|ActorInputEvent{iteration:index(0),sample:index(sample),instructions:Instructions(offset+sample),core:Core::Primary,domain:Domain::A,stack_bounds:[0,0],stack_pointer:0,observation};
        vec![
            row(4,ActorInputObservation::Receive{token:index(1),queue_exit:index(3),outcome:ReceiveOutcome::Message{envelope_command:7,payload:vec![1,42],release_return:index(release),raw_command:1,argument:42,decoded:None,context}}),
            row(5,ActorInputObservation::ReceiveDecision{token:index(1),decision:Decision::Dispatch,context}),
            row(8,ActorInputObservation::Pump{entry:index(6),visits:vec![index(7)],normalizer_result:0}),
        ]
    };
    let left=project_actor_rows(&actor(0,2)).unwrap();
    let right=project_actor_rows(&actor(100,2)).unwrap();
    let action=|rows:&[ActorEvent<ReceivedAction,ActorContext>]| match &rows[0] { ActorEvent::Received{action,..}=>action.clone(),_=>unreachable!() };
    assert_eq!(action(&left),action(&right));
    assert!(project_actor_rows(&actor(100,0)).is_err());
    assert!(project_actor_rows(&actor(100,3)).is_err());
    let observed=|id,input| Witness::<ReceivedAction,(),(),Effects<()>,()>{identity:WitnessId(id),tick:1,event:Event::Consumed{id,input}};
    let a=[observed(5,action(&left))];
    let b=[observed(105,action(&right))];
    let x=publication::Trace{coverage:Coverage::Complete,events:&a,boundaries:&[]};
    let y=publication::Trace{coverage:Coverage::Complete,events:&b,boundaries:&[]};
    assert!(inputs(&left,&x).unwrap()==inputs(&right,&y).unwrap());
}
