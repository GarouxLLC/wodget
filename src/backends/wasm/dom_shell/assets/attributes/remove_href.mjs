          else if (k === 'href') { el._rawExternalHref = null; el.removeAttribute('href'); if (el.hasAttribute('data-external-op')) syncExternalLink(el); }
          else if (k === 'data-external-op') { el.removeAttribute(k); syncExternalLink(el); }
