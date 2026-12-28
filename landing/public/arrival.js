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
    transparent:true,depthWrite:false,uniforms:{opacity:{value:1},aspect:{value:1}},
    vertexShader:`varying vec2 coord;
      void main(){coord=uv;gl_Position=vec4(position.xy,0.999,1.);}`,
    fragmentShader:`varying vec2 coord;
      uniform float opacity,aspect;
      void main(){
        vec2 p=(coord-vec2(.57,.50))*vec2(aspect,1.);
        float glow=exp(-length(p*vec2(1.,2.3))*3.5);
        float edge=exp(-abs(p.y+.09)*11.);
        float v=.033+glow*.45+edge*.12;
        vec2 cell=floor(gl_FragCoord.xy/1.4);
        float star=fract(sin(dot(cell,vec2(45.17,71.33)))*8347.216);
        v+=smoothstep(.998,1.,star)*.42*smoothstep(.48,.96,coord.y);
        gl_FragColor=vec4(v,v,v*1.04,opacity);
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
  const flyers=["scout","bee","watch","orbit"].map(kind=>{
    const bot=drone(kind);
    sky.add(bot.group);
    return bot;
  });
  function update(time,progress){
    const aspect=innerWidth/innerHeight, mobile=innerWidth<=780;
    eye.aspect=aspect;
    eye.updateProjectionMatrix();
    eye.position.set(0,-progress*24,-progress*24);
    backdrop.material.uniforms.aspect.value=aspect;
    backdrop.material.uniforms.opacity.value=1-THREE.MathUtils.smoothstep(progress,.13,.44);
    for(const {sprite,deck,phase,y,offset} of banks){
      const {depth,wind,fade}=deck;
      sprite.visible=progress<fade[1];
      if(!sprite.visible) continue;
      sprite.position.set(offset*Math.max(.48,aspect*.58)+depth*wind*Math.sin(time*.23+phase),
        y+.18*Math.sin(phase+time*.33),-depth);
      sprite.material.opacity=.87*(1-THREE.MathUtils.smoothstep(progress,...fade));
    }
    const places=mobile?
      [[0,.322,.55,.087],[-.32,.32,.8,.044],[.31,.305,.75,.051],[.24,.372,1,.024]]:
      [[-.235,.221,.55,.139],[-.405,.156,.84,.055],[-.045,.176,.93,.065],[.08,.316,1,.039]];
    flyers.forEach((bot,i)=>{
      const [x,y,d,size]=places[i], z=d*10;
      const u=x+.024*Math.sin(time*.45+i*2), v=y+(mobile ? .011 : .026)*Math.cos(time*.61+i);
      bot.target.set(u*aspect*z,v*z,-z);
      bot.group.scale.setScalar(size*z*(mobile ? Math.min(1,aspect*2.25) : Math.min(1,aspect*.79)));
      bot.group.rotation.set(.08,-u*.8+.18*Math.sin(time*.54+i),.08*Math.cos(time*.72+i));
      if(!time || !bot.group.visible || bot.target.distanceTo(bot.group.position)>z*.3) bot.group.position.copy(bot.target);
      bot.group.visible=progress<.55 && !(mobile && i===3);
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
