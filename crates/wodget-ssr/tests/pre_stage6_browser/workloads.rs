//! Shared synthetic workloads for the cross-revision and staged harnesses.
pub(super) fn gen_grid_app_source(rows: usize, cols: usize) -> String {
    let row_items: String = (0..rows)
        .map(|i| format!("{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let col_items: String = (0..cols)
        .map(|i| format!("{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        r#"
app "GridMountBench" {{
  layout workspace;
  actor main {{
    state rows: list<number> = [{row_items}];
    state cols: list<number> = [{col_items}];
    state tick: number = 0;
    action bump() {{ set tick = tick + 1; }}
    view {{
      <section class="grid-root">
        <button class="bump-btn" on:click={{bump()}}>Bump</button>
        <span class="tick-out">{{tick}}</span>
        <div class="grid">
          {{#each rows as r key r}}
            <div class="row">
              {{#each cols as c key c}}
                <span class="cell">{{tick}}</span>
              {{/each}}
            </div>
          {{/each}}
        </div>
      </section>
    }}
  }}
}}
"#
    )
}

pub(super) fn gen_keyed_list_source(initial_len: usize) -> String {
    let mut chunks = Vec::new();
    let mut start = 0;
    while start < initial_len {
        let end = (start + 400).min(initial_len);
        let csv: String = (start..end)
            .map(|i| format!("k{i}"))
            .collect::<Vec<_>>()
            .join(",");
        chunks.push(format!("split(\"{csv}\", \",\")"));
        start = end;
    }
    let seed_expr = if chunks.len() == 1 {
        chunks[0].clone()
    } else {
        format!("flatten([{}])", chunks.join(", "))
    };
    format!(
        r#"
app "KeyedListBench" {{
  layout workspace;
  actor main {{
    state items: list<text> = [];
    state next_key: text = "n";
    action seed() {{
      set items = {seed_expr};
    }}
    action insert_head() {{
      set items = append(items, next_key);
      set next_key = next_key + "x";
    }}
    action reverse_list() {{
      set items = reverse(items);
    }}
    action remove_head() {{
      set items = drop(items, 1);
    }}
    view {{
      <section class="list-root">
        <button class="seed-btn" on:click={{seed()}}>Seed</button>
        <button class="ins-btn" on:click={{insert_head()}}>Ins</button>
        <button class="rev-btn" on:click={{reverse_list()}}>Rev</button>
        <button class="rem-btn" on:click={{remove_head()}}>Rem</button>
        <span class="len-out">{{next_key}}</span>
        <ul class="rows">
          {{#each items as it key it}}
            <li class="row-item">{{it}}</li>
          {{/each}}
        </ul>
      </section>
    }}
  }}
}}
"#
    )
}
