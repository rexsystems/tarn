'use strict';
(()=>{
  const $ = sel => document.querySelector(sel);
  const audio = $('#sound'), volume = $('#volume'), seek = $('#seek'), play = $('#play');
  const sleevePlay = $('#sleeve-play');
  const tracks = [
    {name:'Oh Mallory', length:35, color:'#ed572f'},
    {name:'Hollow Grove', length:32, color:'#287d83'},
    {name:'Crazy Glue', length:29, color:'#b24475'}
  ];
  const peaks = [[4,14,32,28,31,31,23,33,43,42,42,24,22,42,23,41,51,29,38,44,33,39,35,27,36,18,31,53,33,28,61,30,37,44,20,36,44,36,46,33,34,55,72,44,33,30,23,70,36,34,28,15,34,34,39,39,38,41,72,85,91,100,83,90,79,76,88,62,65,67,59,28,27,21,17,40,25,23,33,21,32,89,91,71,65,68,71,58,62,59,43,56,74,35,36,51,46,56,53,41,35,32,43,61,47,55,63,56,53,52,36,62,48,41,37,55,56,59,40,30,30,15,6,4],[4,33,56,68,100,43,40,45,30,29,17,6,12,17,25,13,27,16,6,5,23,7,5,5,4,4,38,43,18,48,56,17,23,7,6,7,28,26,36,57,22,26,8,4,4,8,5,11,32,41,40,17,33,39,8,70,60,41,39,22,13,12,4,4,15,6,4,4,4,8,16,7,7,6,4,4,42,56,28,32,43,20,11,14,4,7,29,23,16,48,28,40,23,10,10,18,11,6,5,4,4,9,54,34,41,45,36,67,59,12,25,20,7,71,68,57,42,19,5,6,4,4,4,4],[4,4,55,42,57,53,44,29,28,23,35,29,45,52,33,37,19,38,49,36,33,44,28,52,40,40,38,42,29,28,14,12,18,83,61,71,67,79,66,100,56,51,35,48,65,69,47,52,64,39,45,90,49,30,42,28,39,32,63,44,76,14,26,15,85,51,79,93,79,44,32,28,19,34,29,34,27,57,23,65,46,39,57,51,67,43,28,27,43,59,24,19,28,17,53,69,34,23,54,39,47,32,52,51,38,39,40,30,46,29,38,29,42,36,51,24,41,28,25,16,10,7,4,4]];
  const reduced = matchMedia('(prefers-reduced-motion: reduce)');
  let index = 0;
  let activeBar = -1;
  const clock = value => Math.floor(value/60)+':'+String(Math.floor(value%60)).padStart(2,'0');
  const barEls = peaks[0].map(() => $('#bars').appendChild(document.createElement('i')));
  const length = () => Number.isFinite(audio.duration) && audio.duration>0 ? audio.duration : tracks[index].length;
  function refresh() {
    const part = audio.currentTime / length();
    seek.value = String(Math.round(part*1000));
    seek.setAttribute('aria-valuetext',clock(audio.currentTime)+' of '+clock(length()));
    $('#elapsed').textContent = clock(audio.currentTime);
    $('#duration').textContent = clock(length());
    const pos = Math.round(part*barEls.length);
    if(pos!==activeBar) {
      barEls.forEach((bar,i)=>bar.classList.toggle('past',i<pos));
      activeBar = pos;
    }
  }
  function state() {
    const playing = !audio.paused && !audio.ended;
    document.body.classList.toggle('playing', playing);
    play.setAttribute('aria-label', playing ? 'Pause' : 'Play');
    sleevePlay.setAttribute('aria-label', (playing?'Pause ':'Play ') + tracks[index].name);
    sleevePlay.querySelector('path').setAttribute('d',play.children[playing?1:0].firstElementChild.getAttribute('d'));
  }
  async function start() {
    $('#failure').textContent = '';
    try { await audio.play(); }
    catch(error) {
      if(error.name !== 'AbortError') $('#failure').textContent = 'Could not play this sample. Try another track.';
    }
    state();
  }
  function select(n, resume = !audio.paused) {
    index = (n+tracks.length)%tracks.length;
    const track=tracks[index];
    $('#failure').textContent = '';
    $('#track-name').textContent = track.name;
    $('#number').textContent = String(index+1);
    document.documentElement.style.setProperty('--disc',track.color);
    for(const cover of document.querySelectorAll('.cover')) cover.src = 'img/sleeve-'+index+'.webp';
    if(!reduced.matches) $('.sleeve').animate([{transform:'translateX(6%) rotate(2deg)',opacity:.68},{transform:'none',opacity:1}],{duration:420,easing:'ease-out'});
    barEls.forEach((bar,i)=>bar.style.height=peaks[index][i]+'%');
    audio.src = 'audio/'+index+'.mp3';
    refresh();
    state();
    if(resume) start();
  }
  sleevePlay.onclick = play.onclick = () => audio.paused ? start() : audio.pause();
  $('#prev').onclick = () => select(index-1);
  $('#next').onclick = () => select(index+1);
  audio.onended = () => select(index+1,index < tracks.length-1);
  audio.onpause = audio.onplay = state;
  audio.ontimeupdate = audio.onloadedmetadata = refresh;
  seek.oninput = () => {
    audio.currentTime = length()*Number(seek.value)/1000;
    refresh();
  };
  audio.onvolumechange = () => {
    $('#mute').setAttribute('aria-label',audio.muted||audio.volume===0 ? 'Unmute':'Mute');
    volume.value = String(audio.muted?0:Math.round(audio.volume*100));
  };
  volume.oninput = () => {audio.muted=false;audio.volume=Number(volume.value)/100};
  audio.volume = .6;
  $('#mute').onclick = () => {
    if(audio.volume===0) {audio.volume=.6;audio.muted=false}
    else audio.muted=!audio.muted;
  };
  barEls.forEach((bar,i)=>bar.style.height=peaks[index][i]+'%');
  refresh();

  const credits = $('#credits');
  $('#artist').onclick = () => credits.showModal();
  credits.onclick = e => {
    if (e.target !== credits) return;
    const box = credits.getBoundingClientRect();
    if (e.clientX < box.left || e.clientX > box.right || e.clientY < box.top || e.clientY > box.bottom) credits.close();
  };
  const tabs = [...document.querySelectorAll('[data-screen]')], screen = $('#screen'), modal = $('#close').closest('dialog');
  for(const tab of tabs) tab.onclick=()=>{
    tabs.forEach(b=>b.setAttribute('aria-pressed',String(b===tab)));
    screen.src='img/'+tab.dataset.screen+'.webp';
    screen.alt='Tarn — '+tab.textContent;
    $('figcaption').textContent=tab.dataset.caption;
    if(!reduced.matches) screen.animate([{opacity:.55},{opacity:1}],{duration:230});
  };
  $('#enlarge').onclick=()=>{
    const photo=modal.querySelector('img');
    photo.src=screen.src;
    photo.alt=screen.alt;
    modal.showModal();
  };
  modal.onclick=e=>{if(e.target===modal||e.target.closest('#close'))modal.close()};
  let reset;
  $('#copy').onclick=async()=>{
    const code=$('.terminal code');
    try {
      await navigator.clipboard.writeText(code.textContent);
      $('#copy').textContent='Copied';
    } catch {
      window.getSelection()?.selectAllChildren(code);
      $('#copy').textContent='Copy selected text';
    }
    clearTimeout(reset);
    reset=setTimeout(()=>$('#copy').textContent='Copy commands',2200);
  };
})();
