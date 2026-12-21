import {
  WebGLRenderer,
  Scene,
  OrthographicCamera,
  BufferAttribute,
  BufferGeometry,
  ShaderMaterial,
  LineSegments,
  Points,
  AdditiveBlending,
  Vector2,
} from 'three'

// position stores curve parameter, strand index and ribbon family. Project in
// screen space so both ends of a ribbon stay attached on very narrow screens.
const vertexShader = `
uniform vec2 size, cursor;
uniform float phase, ratio, collapse;
varying vec4 tint;
const float tau = 6.2831853;
float hash(float n){return fract(sin(n*124.72+9.5)*4735.285);}
void main(){
  float u = position.x, id = position.y, family = position.z;
  float aspect = size.x / size.y;
  float small = 1.0-smoothstep(0.58,1.15,aspect);
  float radius = mix(.080,.069,small);
  float t = phase*.42;
  vec3 p; vec3 color; float a;
  float q = hash(id);
  float seed = hash(id+31.);
  float strand = q*2.-1.;
  float r = tau*seed;
  float center = mix(.72,.68,small);
  if(abs(family) >= 3.){
    // A toroidal cable split open to match the C and its separate endpoint.
    float s = .96 + u*4.65;
    float spin = r+u*9.+t*.9;
    float thick = sqrt(q)*.31;
    float ring = radius*(1. + thick*cos(spin));
    float z = sin(spin)*thick;
    p = vec3(cos(s)*ring, sin(s)*ring,z*radius);
    p.x += p.z * (.45+cursor.x*.5);
    p.y += p.z * (.32+cursor.y*.5);
    color = mix(vec3(.025,.52,1.),vec3(.46,.085,1.),smoothstep(.1,.7,u));
    color = mix(color,vec3(.91,.24,1.),smoothstep(.67,1.,u));
    a = .165+.29*pow(.5+.5*sin(r+u*12.+t),8.);
    if(family>3.5){
      float k = tau*u;
      p = radius*vec3(.84+.245*cos(k)*sqrt(q),.43+.245*sin(k)*sqrt(q),.0);
      color=vec3(.56,.22,1.);
      a=.28;
    }
  }else{
    float side=sign(family);
    float span=aspect*.5-radius*1.45;
    float x = radius*1.45 + u*span;
    float angle = u*mix(8.8,5.1,small) + .5*sin(t+side)+.45*side;
    float scale = mix(1.,.48,small)*(1.-collapse*.88);
    float base = -.018*sin(9.*u+side)+.084*sin(6.6*u+2.46+.32*side+t*.12)*u+.235*u*u;
    float twist = 2.5*angle*.55 + .8*side + sin(t)*.42;
    float w = (.022+.172*u)*(.82+.18*sin(u*16.+side+t));
    float y = w*(sin(twist+strand*1.25)*.73+strand*.22);
    float z = w*cos(twist+strand*1.25);
    if(abs(family)>1.5){
      y = w*(sin(angle-.9+strand*.81+side+t*.38)*.91+strand*.33);
      z = w*cos(angle-.9+strand*.81+side+t*.38);
    }
    y+= (seed-.5)*(.005+u*.018);
    p = vec3(side*x, (base+y+.02*cursor.y*u+z*cursor.x*.38)*scale, z);
    color=mix(vec3(.012,.12,1.),vec3(.08,.69,1.),.5+.5*sin(angle*.6+strand*1.8));
    if(side>0.) color=mix(vec3(.19,.055,1.),vec3(.83,.13,1.),.48+.48*cos(angle*.53+strand*.93));
    a = (.095+.40*pow(seed,5.))*(.62+.38*cos(8.*u+side*t*2.+r));
    if(abs(family)>1.5)a*=.68;
    a*=smoothstep(0.,.16,u);
    #ifdef DUST
      float mist=hash(id+185.);
      float drift=hash(id+74.);
      p.y+=(mist-.5)*(.7*pow(seed,4.)+.07)*scale;
      p.y+=sin(t*3.+r)*.009;
      float blink=pow(.5+.5*cos(r+t*4.),3.);
      a = (.28+blink*.72)*smoothstep(.0,.12,u);
      color+=vec3(.23);
      gl_PointSize=ratio*(.65+pow(drift,5.)*2.4);
    #endif
  }
  vec2 xy=vec2(p.x/aspect, p.y+.5-center);
  gl_Position=vec4(xy*2.,0.,1.);
  tint=vec4(color,a * min(ratio,1.55));
}`
const fragmentShader = `
varying vec4 tint;
void main(){
  gl_FragColor=tint;
  #ifdef DUST
    gl_FragColor.a*=1.-smoothstep(.15,.5,length(gl_PointCoord-.5));
  #endif
}`

export function start(canvas: HTMLCanvasElement, initial: boolean) {
  const context = canvas.getContext('webgl2', { alpha: true, antialias: true, powerPreference: 'low-power' })
  if (!context) throw new Error('Use static art')
  const renderer = new WebGLRenderer({ canvas, context, alpha: true, antialias: true })
  const scene = new Scene()
  const camera = new OrthographicCamera(-1, 1, 1, -1, 0, 2)
  const holder = canvas.parentElement!
  const uniforms = {
    size: { value: new Vector2() },
    cursor: { value: new Vector2() },
    phase: { value: 0 },
    ratio: { value: 1 },
    collapse: { value: 0 },
  }
  const mobile = canvas.clientWidth < 700
  const lines: number[] = []
  const dust: number[] = []
  for (const side of [-1, 1]) {
    for (let n = 1; n <= (mobile ? 220 : 460); n++) {
      const family = side * (n % 3 === 0 ? 2 : 1)
      const steps = mobile ? 56 : 110
      for (let j = 0; j < steps; j++) lines.push(j / steps, n, family, (j + 1) / steps, n, family)
    }
    for (let n = 0; n < (mobile ? 700 : 2200); n++) dust.push((n * 0.618033989) % 1, n + side * 5000, side)
  }
  for (let n = 0; n < 210; n++) {
    const family = n < 175 ? 3 : 4
    for (let j = 0; j < 100; j++) lines.push(j / 100, n, family, (j + 1) / 100, n, family)
  }
  for (const data of [lines, dust]) {
    const geo = new BufferGeometry()
    geo.setAttribute('position', new BufferAttribute(new Float32Array(data), 3))
    const mat = new ShaderMaterial({
      uniforms,
      vertexShader,
      fragmentShader,
      defines: data === dust ? { DUST: 1 } : {},
      blending: AdditiveBlending,
      transparent: true,
      depthTest: false,
      depthWrite: false,
    })
    const mesh = data === dust ? new Points(geo, mat) : new LineSegments(geo, mat)
    mesh.frustumCulled = false
    scene.add(mesh)
  }
  const target = new Vector2()
  let frame = 0,
    last = 0,
    visible = true,
    paused = initial
  function draw(now: number) {
    if (!visible || document.hidden || renderer.getContext().isContextLost()) return
    if (!paused) {
      frame = requestAnimationFrame(draw)
      if (now - last < 1000 / 36) return
      uniforms.phase.value += Math.min(60, now - last) * 0.001
      last = now
      uniforms.cursor.value.lerp(target, 0.075)
      uniforms.collapse.value = Math.min(1, window.scrollY / canvas.clientHeight)
    }
    renderer.render(scene, camera)
    holder.classList.add('ready')
  }
  function resume() {
    cancelAnimationFrame(frame)
    last = 0
    draw(performance.now())
  }
  function resize() {
    const { clientWidth: w, clientHeight: h } = canvas
    uniforms.size.value.set(w, h)
    uniforms.ratio.value = Math.min(window.devicePixelRatio, 1.75)
    renderer.setPixelRatio(uniforms.ratio.value)
    renderer.setSize(w, h, false)
    resume()
  }
  window.addEventListener(
    'pointermove',
    (e) => target.set((e.clientX / innerWidth) * 2 - 1, 1 - (e.clientY / innerHeight) * 2),
    { passive: true },
  )
  new ResizeObserver(resize).observe(holder)
  new IntersectionObserver(([e]) => {
    visible = e.isIntersecting
    resume()
  }).observe(holder)
  document.addEventListener('visibilitychange', resume)
  canvas.addEventListener('webglcontextlost', () => holder.classList.remove('ready'))
  canvas.addEventListener('webglcontextrestored', resize)
  resize()
  return (next: boolean) => {
    paused = next
    resume()
  }
}
