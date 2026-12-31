          } else if (k === 'href' && el.hasAttribute('data-external-op')) {
            el._rawExternalHref = v;
            syncExternalLink(el);
