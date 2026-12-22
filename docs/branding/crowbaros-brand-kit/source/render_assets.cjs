const fs=require('fs');const path=require('path');
const modules='/home/jasona/.cache/codex-runtimes/codex-primary-runtime/dependencies/node/node_modules';
const sharp=require(path.join(modules,'sharp'));const {chromium}=require(path.join(modules,'playwright'));
const root=path.resolve(__dirname,'..');
(async()=>{
 for(const file of fs.readdirSync(path.join(root,'logos/svg')).filter(x=>x.endsWith('.svg'))){const input=path.join(root,'logos/svg',file);const m=await sharp(input).metadata();await sharp(input).resize(m.width*2,m.height*2).png().toFile(path.join(root,'logos/png',file.replace('.svg','@2x.png')));}
 for(const size of [16,24,32,48,64,128,256,512,1024]){const src=size<=32?'crowbaros-mark-micro.svg':'crowbaros-mark-primary.svg';await sharp(path.join(root,'logos/svg',src)).resize(size,size).png().toFile(path.join(root,'logos/png',`crowbaros-mark-${size}.png`));}
 for(const size of [32,180,192,512])await sharp(path.join(root,'logos/svg/crowbaros-app-icon.svg')).resize(size,size).png().toFile(path.join(root,'logos/png',`crowbaros-app-icon-${size}.png`));
 for(const file of fs.readdirSync(path.join(root,'wallpapers')).filter(x=>x.endsWith('.svg')))await sharp(path.join(root,'wallpapers',file)).png().toFile(path.join(root,'wallpapers',file.replace('.svg','.png')));
})().catch(e=>{console.error(e);process.exit(1)});
