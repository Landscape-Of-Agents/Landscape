import * as THREE from "./vendor/three/three.module.min.js";

// A backlit bank of clouds. Bake the fine detail once, then move the layers
// independently in perspective as the camera passes through them.
function cloudTexture(seed){
  const n=384, data=new Uint8Array(n*n*4);
  const noise=new Float32Array(65536);
  for(let i=0;i<noise.length;i++){
    seed=seed*16807%2147483647;
    noise[i]=seed/2147483647;
  }
  function sample(x,y){
    const i=Math.floor(x), j=Math.floor(y), p=i+j*256;
    let u=x-i,v=y-j;
    u=u*u*(3-2*u);v=v*v*(3-2*v);
    return (noise[p]*(1-u)+noise[p+1]*u)*(1-v)+(noise[p+256]*(1-u)+noise[p+257]*u)*v;
  }
  const field=new Float32Array(n*n);
  for(let y=0;y<n;y++) for(let x=0;x<n;x++){
    let a=.82,value=0;
    for(let f=3;f<=192;f*=2){
      value+=a*(sample(x*f/n,y*f/n)-.5);
      a*=.57;
    }
    field[y*n+x]=.54-3.25*((x/n-.5)**2+(y/n-.5)**2)+value;
  }
  for(let i=0;i<field.length;i++){
    const density=field[i], x=i%n, y=Math.floor(i/n);
    const rim=Math.max(0,density-(field[i+n*11+3]||0));
    const light=Math.min(1,.12+.55*y/n+rim*.9-.35*density);
    const edge=Math.min(x,y,n-x,n-y)/42;
    const shade=Math.max(0,light)*224;
    data.set([shade,shade,shade*1.03,255*THREE.MathUtils.smoothstep(density,0,.36)*Math.min(1,edge)],4*i);
  }
  const map=new THREE.DataTexture(data,n,n);
  map.colorSpace=THREE.SRGBColorSpace;
  map.magFilter=THREE.LinearFilter;
  map.minFilter=THREE.LinearMipmapLinearFilter;
  map.generateMipmaps=true;
  map.needsUpdate=true;
  return map;
}

export function createArrival(city,drone){
  const sky=new THREE.Scene(), eye=new THREE.PerspectiveCamera(53.13,1,.01,180);
  sky.environment=city.environment;
  sky.environmentIntensity=.7;
  sky.add(new THREE.HemisphereLight(0xffffff,0x222225,1.15));
  const light=new THREE.DirectionalLight(0xffffff,3.5);
  light.position.set(1,3,1);
  sky.add(light);
  const backdrop=new THREE.Mesh(new THREE.PlaneGeometry(2,2),new THREE.ShaderMaterial({
    transparent:true,depthWrite:false,uniforms:{opacity:{value:1},aspect:{value:1},clockTime:{value:0},moon:{value:new THREE.Vector3()}},
    vertexShader:`varying vec2 coord;
      void main(){coord=uv;gl_Position=vec4(position.xy,0.999,1.);}`,
    fragmentShader:`varying vec2 coord;
      uniform float opacity,aspect,clockTime;
      uniform vec3 moon;
      float hash(vec2 p){
        vec3 q=fract(p.xyx*vec3(.1031,.1030,.0973));
        q+=dot(q,q.yzx+33.33);
        return fract((q.x+q.y)*q.z);
      }
      float noise(vec2 p){
        vec2 i=floor(p), f=fract(p);
        f=f*f*(3.-2.*f);
        return mix(mix(hash(i),hash(i+vec2(1,0)),f.x),
                   mix(hash(i+vec2(0,1)),hash(i+1.),f.x),f.y);
      }
      float stars(vec2 p,float seed){
        vec2 cell=floor(p);
        float magnitude=hash(cell+seed);
        if(magnitude<.76) return 0.;
        vec2 offset=vec2(hash(cell+13.),hash(cell-51.))*.7+.15;
        float bright=pow(magnitude,16.);
        float d=length(fract(p)-offset);
        float core=1.-smoothstep(.008,.042+.028*bright,d);
        return (.48+.33*bright+.09*sin(clockTime*.95+magnitude*280.))*core
             + .12*bright*exp(-240.*d*d);
      }
      float craters(vec2 p){
        vec2 i=floor(p);
        float size=.05+.29*hash(i);
        float d=length(fract(p)-.5)/size;
        return (.07*exp(-pow(abs(d-1.)*5.,2.))-.115*(1.-smoothstep(.5,1.,d)))*hash(i+37.);
      }
      float lunarSurface(vec2 q){
        vec3 n=vec3(q,sqrt(max(0.,1.-dot(q,q))));
        // Rotate the surface beneath a fixed light, one turn every two minutes.
        float angle=clockTime*.05236;
        vec3 surface=n;
        surface.xz=mat2(cos(angle),sin(angle),-sin(angle),cos(angle))*n.xz;
        vec2 rock=surface.xy*3.+surface.z*.5+7.;
        float sum=0.,amp=.5;
        for(int j=0;j<6;j++){
          sum+=(noise(rock)+noise(surface.zy*3.+surface.x*.5+rock.yx))*.5*amp;
          rock=mat2(1.7,1.2,-1.2,1.7)*rock;
          amp*=.53;
        }
        float sea=smoothstep(.45,.64,sum);
        // Crossfade projections so craters don't pop as they round the limb.
        float pits=mix(craters(surface.zy*4.)+craters(surface.zy*13.),
                       craters(surface.xy*4.)+craters(surface.xy*13.),
                       smoothstep(-.3,.3,abs(surface.z)-abs(surface.x)));
        float albedo=1.04-.32*sea+.15*(noise(rock)-.5)+pits;
        float light=dot(n,normalize(vec3(-.52,.34,1.)));
        return albedo*(.24+.76*pow(max(light,0.),.44));
      }
      void main(){
        vec2 p=(coord-vec2(.57,.50))*vec2(aspect,1.);
        float glow=exp(-length(p*vec2(1.,2.3))*3.5);
        float edge=exp(-abs(p.y+.09)*11.);
        float v=.026+glow*.45+edge*.12;
        vec2 field=p*840.;
        v+=(stars(field/24.,4.)+stars(field/39.,83.))*smoothstep(.23,.65,coord.y);
        vec2 q=(coord-moon.xy)*vec2(aspect,1.)/moon.z;
        float d=length(q), aa=fwidth(d);
        v+=.23*exp(-max(d-1.,0.)*1.85)+.085*exp(-d*.43);
        if(d<1.+aa) v=mix(lunarSurface(q),v,smoothstep(1.-aa,1.+aa,d));
        gl_FragColor=vec4(v,v,v*1.035,opacity);
      }`
  }));
  backdrop.frustumCulled=false;
  backdrop.renderOrder=-100;
  sky.add(backdrop);
  // Crossing heights are measured along the descent. Each deck moves past
  // the camera independently, with clear air between the banks.
  const maps=[cloudTexture(31),cloudTexture(932)];
  const decks=[
    {depth:52, height:2.1, size:10, wind:.009, light:0x86868b, fade:[.08,.28]},
    {depth:30, height:15.8, size:8.4, wind:-.026, light:0xbababf, fade:[.66,.81]},
    {depth:22, height:10, size:6.3, wind:.043, light:0xeeeeef, fade:[.43,.57]},
    {depth:13, height:4.6, size:4.9, wind:-.055, light:0xccccce, fade:[.21,.34]}
  ];
  const banks=[];
  decks.forEach((deck,layer)=>{
    for(let j=-5;j<=5;j++){
      const {depth,height,size,light}=deck;
      const phase=layer*11+j;
      const sprite=new THREE.Sprite(new THREE.SpriteMaterial({
        map:maps[Math.abs(phase)%2],color:light,transparent:true,depthWrite:false,toneMapped:false
      }));
      const radius=size*(1+.19*Math.cos(phase*9));
      sprite.scale.set(radius*2.5,radius,1);
      sprite.material.rotation=Math.sin(phase*16)*.19;
      sprite.renderOrder=-10+layer;
      const y=-height+size*(.17*Math.cos(phase*11)+.09*Math.abs(j));
      banks.push({sprite,deck,phase,y,offset:j*depth*.25});
      sky.add(sprite);
    }
  });
  const wisps=[0,1,2].map(i=>{
    const cloud=new THREE.Sprite(new THREE.SpriteMaterial({
      map:maps[i%2],transparent:true,depthWrite:false,toneMapped:false,opacity:.35
    }));
    cloud.renderOrder=-15;
    cloud.material.rotation=.08-.07*i;
    sky.add(cloud);
    return cloud;
  });
  const flyers=Array.from({length:4},()=>{
    const bot=drone("assistant");
    sky.add(bot.group);
    return bot;
  });
  function update(time,progress){
    const aspect=innerWidth/innerHeight, mobile=innerWidth<=780;
    eye.aspect=aspect;
    eye.updateProjectionMatrix();
    eye.position.set(0,-progress*24,-progress*24);
    const {uniforms}=backdrop.material;
    uniforms.aspect.value=aspect;
    uniforms.clockTime.value=time;
    // The moon stays behind the wisps and rises out of view on descent.
    const radius=mobile?Math.min(.054,.096*aspect):Math.min(.08,.057*aspect);
    uniforms.moon.value.set(mobile ? .77:.523,Math.min(mobile ? .797:.752,1-80/innerHeight-radius)+progress*.58,radius);
    backdrop.material.uniforms.opacity.value=1-THREE.MathUtils.smoothstep(progress,.13,.44);
    for(const {sprite,deck,phase,y,offset} of banks){
      const {depth,wind,fade}=deck;
      sprite.visible=progress<fade[1];
      if(!sprite.visible) continue;
      sprite.position.set(offset*Math.max(.48,aspect*.58)+depth*wind*Math.sin(time*.23+phase),
        y+.18*Math.sin(phase+time*.33),-depth);
      sprite.material.opacity=.87*(1-THREE.MathUtils.smoothstep(progress,...fade));
    }
    wisps.forEach((cloud,i)=>{
      const depth=40-i*4;
      const center=uniforms.moon.value;
      const x=(center.x-.5)*aspect+radius*((i-1)*2.3+.6*Math.sin(time*.11+i));
      cloud.position.set(x*depth,(center.y-.5-radius*(.48+i*.26))*depth,-depth);
      cloud.scale.set(radius*depth*6,radius*depth*1.18,1);
      cloud.material.opacity=.42*(1-THREE.MathUtils.smoothstep(progress,0,.25));
    });
    const places=mobile?
      [[-.083,.308,.55,.095],[-.356,.277,.8,.048]]:
      [[-.235,.221,.55,.135],[-.405,.156,.84,.064],[-.079,.161,.93,.054],[.198,.322,1,.048]];
    flyers.forEach((bot,i)=>{
      if(!places[i] || progress>=.55){
        bot.group.visible=false;
        return;
      }
      const [x,y,d,size]=places[i], z=d*10;
      const u=x+(i===2 ? .008 : .024)*Math.sin(time*.45+i*2), v=y+(mobile ? .011 : .026)*Math.cos(time*.61+i);
      bot.target.set(u*aspect*z,v*z,-z);
      bot.group.scale.setScalar(size*z*(mobile ? Math.min(1,aspect*2.25) : Math.min(1,aspect*.79)));
      bot.group.rotation.set(v+.04,-u*aspect+.1*Math.sin(time*.54+i),.05*Math.cos(time*.72+i));
      if(!time || !bot.group.visible || bot.target.distanceTo(bot.group.position)>z*.3) bot.group.position.copy(bot.target);
      bot.group.visible=true;
    });
  }
  return {
    update,
    hide(){ for(const bot of flyers) bot.group.visible=false; },
    render(renderer){
      renderer.autoClear=false;
      renderer.clearDepth();
      renderer.render(sky,eye);
      renderer.autoClear=true;
    }
  };
}
