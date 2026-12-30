          e.preventDefault();
          if(!live)return;
          const sample=readPaste(e);
          if(!sample)return;
          const pasted=sample.text;
