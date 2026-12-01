pub const SOURCE: &str = r#"app "Graphics interactions" {layout workspace;
style{
 .field{touch-action:auto;width:240px;height:200px;overflow:auto;background:linear-gradient(to bottom,#fff 0%,#88aaff 100%);}
 .policy{touch-action:manipulation;}
 .tall{height:1000px;}
 .tap{width:120px;height:44px;}
 .score{fill:#fff;stroke:#000;stroke-width:1;}
 .wing{fill:red;transform-origin:center;transform-box:fill-box;animation:flap 1s infinite alternate;}
 @keyframes flap{from{transform:scaleY(.5);}to{transform:scaleY(1);}}
 .pivot{fill:blue;transform-origin:center;transform-box:fill-box;transform:scaleX(-1);}
 .focusable{outline:none;}
 .focusable:focus-visible{outline:2px solid blue;}
}
actor main{
 state clicks:number=0;
 state policy:bool=false;
 action enable(){set policy=true;}
 action tap(){set clicks=clicks+1;}
 view{
  <button class="tap" on:click={tap()}>Tap</button><output class="clicks">{clicks}</output>
  <button class="enable" on:click={enable()}>Enable touch policy</button>
  <div class={if policy then "field policy" else "field"}><div class="tall">Touch scrolling</div></div>
  <svg viewBox="0 0 200 100" width="200" height="100">
   <text class="score" x="10" y="30">42</text>
   <rect class="wing" x="40" y="40" width="30" height="20"></rect>
   <rect class="pivot" x="100" y="40" width="30" height="20"></rect>
  </svg>
  <button class="focusable" on:click={tap()}>Focus</button>
 }
}}"#;
