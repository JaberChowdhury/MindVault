// Gate render harness: cargo run -p florilegium --example gate -- <outdir>
// Emits SVG per subsystem/theme + shape counts. Convert with rsvg-convert.
use florilegium::*;
use std::fmt::Write as _;
fn svg(shapes:&[Shape],w:f32,h:f32)->String{
 let mut s=format!("<svg xmlns='http://www.w3.org/2000/svg' width='{w}' height='{h}' viewBox='0 0 {w} {h}'><rect width='100%' height='100%' fill='white'/>");
 for sh in shapes{let mut d=String::new();
  for seg in &sh.path{match seg{Seg::Move(p)=>{let _=write!(d,"M{:.1} {:.1}",p.x,p.y);}Seg::Line(p)=>{let _=write!(d,"L{:.1} {:.1}",p.x,p.y);}Seg::Cubic(a,b,c)=>{let _=write!(d,"C{:.1} {:.1} {:.1} {:.1} {:.1} {:.1}",a.x,a.y,b.x,b.y,c.x,c.y);}Seg::Close=>d.push('Z'),}}
  let f=sh.fill.map(|p|format!("fill='rgb({},{},{})' fill-opacity='{:.2}'",(p.r*255.)as u8,(p.g*255.)as u8,(p.b*255.)as u8,p.a)).unwrap_or("fill='none'".into());
  let st=sh.stroke.map(|p|format!("stroke='rgb({},{},{})' stroke-opacity='{:.2}' stroke-width='{:.2}'",(p.r*255.)as u8,(p.g*255.)as u8,(p.b*255.)as u8,p.a,sh.width)).unwrap_or_default();
  let _=write!(s,"<path d='{d}' {f} {st}/>");}
 s.push_str("</svg>");s}
fn main(){
 let out=std::env::args().nth(1).unwrap_or("/tmp/fl-gates".into());
 std::fs::create_dir_all(&out).unwrap();
 let page=PageCtx{page:1,pages:4,heading_ys:vec![180.,420.]};
 for theme in Theme::ALL{
  let mut o=Options::default();o.theme=theme;o.tracery=true;
  let shapes=grow_page(&o,&page,Rect::new(10.,10.,170.,780.),Rect::new(200.,10.,380.,780.));
  println!("{} shapes={} segs={}",theme.id(),shapes.len(),shapes.iter().map(|s|s.path.len()).sum::<usize>());
  std::fs::write(format!("{out}/margin-{}.svg",theme.id()),svg(&shapes,220.,800.)).unwrap();
  let fill=grow_fill(&o,&page,Rect::new(10.,10.,560.,420.));
  println!("{} fill shapes={}",theme.id(),fill.len());
  std::fs::write(format!("{out}/fill-{}.svg",theme.id()),svg(&fill,580.,440.)).unwrap();
 }
 let mut o=Options::default();o.tracery=true;
 let hp=headpiece(&o,Rect::new(10.,10.,420.,150.));
 println!("headpiece shapes={}",hp.len());
 std::fs::write(format!("{out}/headpiece.svg"),svg(&hp,440.,170.)).unwrap();
}
