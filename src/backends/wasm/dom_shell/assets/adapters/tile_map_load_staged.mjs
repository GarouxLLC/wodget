        entry.key=key;
        const source=new URL(url,document.baseURI);
        if(source.origin!==new URL(tiles.origin||location.origin).origin)throw Error('tile origin mismatch');
        img.src=source.href;
