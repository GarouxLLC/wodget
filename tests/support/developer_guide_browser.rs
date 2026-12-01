#[test]
#[ignore = "requires real Chromium and loopback IO; run explicitly"]
fn developer_guide_hello_world_updates_bindings_actions_and_branches() {
    let linked = wodget::source_files::load(
        std::path::Path::new("examples/hello-world/app.wodget"),
        None,
    )
    .unwrap();
    let policy =
        serde_json::from_str(include_str!("../../examples/hello-world/policy.json")).unwrap();
    super::run_browser(
        linked.compile(&policy, false).unwrap(),
        r#"
const root=document.querySelector('[data-compartment=greeter]');
const greeting=root.querySelector('.greeting'),input=root.querySelector('input');
expect(greeting.textContent==='Hello, World!','initial greeting');
expect(root.querySelector('.count').textContent==='0','initial count');
input.value='Ada';input.dispatchEvent(new Event('input',{bubbles:true}));
expect(greeting.textContent==='Hello, Ada!','bound input updates derive');
root.querySelector('.increment').click();root.querySelector('.increment').click();
expect(root.querySelector('.count').textContent==='2','actions update local state');
const board=document.querySelector('[data-compartment=reader] .board-message');
expect(board.textContent==='Nobody has posted yet.','initial board data');
root.querySelector('.share').click();
expect(board.textContent==='Someone clicked Add one 2 times.','post capability writes the board the reader shows');
expect(!board.textContent.includes('Ada'),'the typed name is not posted');
expect(root.querySelector('.hint').textContent==='The view follows your state.','conditional branch updates');
input.value='<script>text only</script>';input.dispatchEvent(new Event('input',{bubbles:true}));
expect(greeting.textContent==='Hello, <script>text only</script>!'&&!greeting.querySelector('script'),'interpolation is text');
root.querySelector('.reset').click();
expect(input.value==='World'&&greeting.textContent==='Hello, World!','state updates the input and derive');
expect(root.querySelector('.count').textContent==='0'&&root.querySelector('.hint').textContent==='Click Add one to change local state.','reset restores branch');
expect(!document.querySelector('[data-runtime-error]'),'hello world has no runtime error');
"#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO; run explicitly"]
fn developer_guide_edits_save_privately_and_publish_to_the_reader() {
    let linked = wodget::source_files::load(
        std::path::Path::new("examples/developer-guide/app.wodget"),
        None,
    )
    .unwrap();
    let policy =
        serde_json::from_str(include_str!("../../examples/developer-guide/policy.json")).unwrap();
    super::run_browser(
        linked.compile(&policy, false).unwrap(),
        r#"
const editor=document.querySelector('[data-compartment=editor]');
const reader=document.querySelector('[data-compartment=reader]');
const edit=(element,value)=>{element.value=value;element.dispatchEvent(new Event('input',{bubbles:true}));};
expect(reader.querySelector('.message').textContent==='A public announcement.','initial board data');
edit(editor.querySelector('textarea'),'Private tutorial draft');
editor.querySelector('.save').click();
expect(editor.querySelector('.saved').textContent==='Private tutorial draft','notebook capability saves bound input');
expect(!reader.textContent.includes('Private tutorial draft'),'reader does not show the notebook draft');
edit(editor.querySelector('input'),'Public tutorial update');
editor.querySelector('.publish').click();
expect(reader.querySelector('.message').textContent==='Public tutorial update','board write invalidates reader view');
edit(editor.querySelector('input'),'x'.repeat(121));
expect(editor.querySelector('.publish').disabled,'derived state disables overlong announcement');
editor.querySelector('.publish').click();
expect(reader.querySelector('.message').textContent==='Public tutorial update','disabled interaction leaves board value intact');
expect(!document.querySelector('[data-runtime-error]'),'tutorial has no runtime error');
"#,
    );
}
