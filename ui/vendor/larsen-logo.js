/* Fichier produit par tools/logo/build.js à partir de tools/logo/logo.js : ne pas le modifier ici. */
window.LarsenLogo = (function () {
var module = { exports: {} }, require = {};
// Logo Larsen : ruban noué. Usage : node logo.js <dossier> → un SVG 1024×1024 par couleur, trait et apparence.
// Règle : la bande extérieure est claire (cl) sur fond sombre (bs), encre (en) sur fond clair (bc).
let U=0;
const LG=(i,a,b)=>`<linearGradient id="${i}" gradientUnits="userSpaceOnUse" x1="200" y1="180" x2="800" y2="860"><stop offset="0" stop-color="${a}"/><stop offset="1" stop-color="${b}"/></linearGradient>`;
const BEZ=segs=>{const o=[];segs.forEach((s,k)=>{for(let j=k?1:0;j<=90;j++){const t=j/90,u=1-t;o.push([0,1].map(i=>u**3*s[0][i]+3*u*u*t*s[1][i]+3*u*t*t*s[2][i]+t**3*s[3][i]))}});return o};
const AXE=(pts,w,pow)=>{const n=pts.length-1,L=[0];for(let i=1;i<=n;i++)L.push(L[i-1]+Math.hypot(pts[i][0]-pts[i-1][0],pts[i][1]-pts[i-1][1]));const W=i=>w[0]+(w[1]-w[0])*(L[i]/L[n])**pow;
 return {n,L,W,at:(i,k,ds=0)=>{const a=pts[Math.max(0,i-1)],b=pts[Math.min(n,i+1)],d=Math.hypot(b[0]-a[0],b[1]-a[1])||1,tx=(b[0]-a[0])/d,ty=(b[1]-a[1])/d;return [pts[i][0]-ty*W(i)*k+tx*ds,pts[i][1]+tx*W(i)*k+ty*ds]}}};
const PJ=p=>p.map(v=>v.toFixed(1)).join(' ');
const SUITE=BEZ([[[-180,800],[330,800],[850,740],[800,365]],[[800,365],[768,125],[420,125],[388,365]],[[388,365],[338,740],[700,800],[1204,800]]]);
const FONCE=(h,k)=>'#'+[1,3,5].map(i=>Math.round(parseInt(h.slice(i,i+2),16)*k).toString(16).padStart(2,'0')).join('');
const PX={
 mire:{n:'Mire',c:['#1f7f7c','#f0b23c','#dd4b34'],cl:'#fbeed3',en:'#2b2622',bs:'#1d1a17',bc:'#f7efde'},
 actuelle:{n:'Braise',c:['#6a2fd0','#dd4a48','#f2a445'],cl:'#ffefd0',en:'#2a1450',bs:'#17101f',bc:'#fbf1e2'},
 salle:{n:'Salle obscure',c:['#8a1520','#c92b2f','#ee9440'],cl:'#ffe9c4',en:'#3a0c10',bs:'#160709',bc:'#fbeee0'},
 lagon:{n:'Lagon',c:['#0d5a88','#1596a8','#66e3c4'],cl:'#e9fff4',en:'#06283c',bs:'#07141a',bc:'#eaf7f1'},
 framboise:{n:'Framboise',c:['#7d1250','#d42763','#ff8593'],cl:'#ffe3dc',en:'#3d0826',bs:'#1a0812',bc:'#fdeeea'},
 vumetre:{n:'Vumètre',c:['#1c6b35','#6fbf2f','#d8ee3c'],cl:'#fbffd6',en:'#10331b',bs:'#0b110b',bc:'#f5f8e2'},
 cobalt:{n:'Cobalt',c:['#ffb43a','#8db2ff','#3f6cf5'],cl:'#e6edff',en:'#16279c',bs:'#0b1030',bc:'#f3eee3'}};
const TR={plein:'Plein',fils:'Fils',trois:'Trois bandes'};
const TEINTE=(g,h)=>'#'+[1,3,5].map(i=>Math.round(parseInt(h.slice(i,i+2),16)*g).toString(16).padStart(2,'0')).join('');
const TINT='#ffffff'; // teinté : niveaux de gris, iOS applique la couleur
// nu : sans fond, pour l'interface. Les ombres restent sur le ruban, ses extrémités s'effacent.
const LOGO=(pal,trait,mode,gris,nu)=>{const p=PX[pal],clair=mode=='clair',te=mode=='teinte',t=h=>gris?TEINTE(h,'#ffffff'):TEINTE(h,TINT);
 let c=te?[.36,.56,.78,1].map(t):[...p.c,clair?p.en:p.cl];if(trait=='trois')c=[c[0],c[2],c[3]];
 const bg=te?'#0d0d0f':clair?p.bc:p.bs,sh=clair?p.en:'#000000',so=clair?.38:.55,N=c.length,A=AXE(SUITE,[300,300],1),u='v'+(++U),fil=trait=='fils',pas=1/N,h=fil?pas*.31:pas/2+.003;
 const poly=(a,b,k0,k1)=>{const q=[],r=[];for(let i=a;i<=b;i++){q.push(PJ(A.at(i,typeof k0=='function'?k0(i):k0)));r.unshift(PJ(A.at(i,typeof k1=='function'?k1(i):k1)))}return 'M'+q.join('L')+'L'+r.join('L')+'Z'};
 const I=x=>Math.round(x*A.n),mil=j=>(j+.5)*pas-.5,ec=i=>1+1.75*Math.max(0,1-i/A.n/.2)**1.3;
 let s=`<defs>${c.map((k,i)=>LG(u+'g'+i,k,FONCE(k,.82))).join('')}<filter id="${u}a" x="-30%" y="-30%" width="160%" height="160%"><feGaussianBlur stdDeviation="14"/></filter><filter id="${u}b" x="-30%" y="-30%" width="160%" height="160%"><feGaussianBlur stdDeviation="28"/></filter>${nu?`<linearGradient id="${u}f" gradientUnits="userSpaceOnUse" x1="15" y1="0" x2="215" y2="0"><stop stop-color="#000"/><stop offset="1" stop-color="#000" stop-opacity="0"/></linearGradient><linearGradient id="${u}h" gradientUnits="userSpaceOnUse" x1="1015" y1="0" x2="915" y2="0"><stop stop-color="#000"/><stop offset="1" stop-color="#000" stop-opacity="0"/></linearGradient><linearGradient id="${u}k" gradientUnits="userSpaceOnUse" x1="0" y1="1015" x2="0" y2="880"><stop stop-color="#000"/><stop offset="1" stop-color="#000" stop-opacity="0"/></linearGradient><mask id="${u}m" maskUnits="userSpaceOnUse" x="0" y="0" width="1024" height="1024"><rect width="1024" height="1024" fill="#fff"/><rect width="1024" height="1024" fill="url(#${u}f)"/><rect width="1024" height="1024" fill="url(#${u}h)"/><rect width="1024" height="1024" fill="url(#${u}k)"/></mask>`:''}</defs>${nu?`<g mask="url(#${u}m)">`:`<rect width="1024" height="1024" fill="${bg}"/>`}`;
 const brins=[];let dessous='';
 for(let j=N-1;j>=0;j--){const d=poly(0,I(.31),i=>mil(j)*ec(i)-h,i=>mil(j)*ec(i)+h);brins.push(d);s+=`${nu?'':`<path d="${d}" fill="${sh}" opacity="${so*.7}" filter="url(#${u}a)" transform="translate(5 14)"/>`}<path d="${d}" fill="url(#${u}g${j})"/>`}
 [[.27,.52],[.5,1,.58,.98]].forEach(([a,b,sa,sb],pi)=>{const a1=Math.max(0,I(a)-14),b1=Math.min(A.n,I(b)+14);
  if(sa){const o=`<path d="${poly(I(sa),I(sb),-.5,.5)}" fill="${sh}" opacity="${so}" filter="url(#${u}b)" transform="translate(8 24)"/>`;s+=nu?`<clipPath id="${u}s">${dessous}</clipPath><g clip-path="url(#${u}s)">${o}</g>`:o}
  s+=`<clipPath id="${u}c${pi}"><path d="${poly(I(a),I(b),fil?-.52:-.5,fil?.52:.5)}"/></clipPath><g clip-path="url(#${u}c${pi})"><g opacity=".999">`;
  if(!pi)dessous=(fil?[]:[poly(I(a),I(b),-.5,.5)]).concat(brins,fil?c.map((k,j)=>poly(a1,b1,mil(j)-h,mil(j)+h)):[]).map(d=>`<path d="${d}"/>`).join('');
  if(fil&&pi&&!nu)s+=`<path d="${poly(a1,b1,-.53,.53)}" fill="${bg}"/>`;
  for(let j=N-1;j>=0;j--){const d=poly(a1,b1,fil?mil(j)-h:-.52,j==N-1&&!fil?.52:mil(j)+h);if(j<N-1&&!(nu&&fil)||fil&&!nu)s+=`<path d="${d}" fill="${sh}" opacity="${so*(fil?.6:1)}" filter="url(#${u}a)" transform="translate(5 13)"/>`;s+=`<path d="${d}" fill="url(#${u}g${j})"/>`}
  s+='</g></g>'});return nu?s+'</g>':s};

const svg=(p,t,m)=>`<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 1024 1024">${LOGO(p,t,m)}</svg>`;
// Logo sans fond, à poser directement sur l'interface.
const symbole=(p,t,m)=>`<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 1024 1024">${LOGO(p,t,m,false,true)}</svg>`;
module.exports={PX,TR,svg,symbole};
if(require.main===module){const fs=require('fs'),d=process.argv[2]||'logos';fs.mkdirSync(d,{recursive:true});
 for(const p in PX)for(const t in TR)for(const m of ['clair','sombre','teinte'])fs.writeFileSync(`${d}/${p}-${t}-${m}.svg`,svg(p,t,m))}

return module.exports;
})();
