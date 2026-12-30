            } else if (cmd === 'zoom_in') {
              zoomAt(1, width / 2, height / 2);
            } else if (cmd === 'zoom_out') {
              zoomAt(-1, width / 2, height / 2);
            } else if (cmd === 'fit_view') {
              fitView();
            }
          }
          schedule();
        },
        dispose() {
          live = false;
          if (rafId) { cancelAnimationFrame(rafId); rafId = 0; }
          ro.disconnect();
          clearCache();
          canvas.removeEventListener('pointerdown', onPointerDown);
          canvas.removeEventListener('pointermove', onPointerMove);
          canvas.removeEventListener('pointerup', onPointerUp);
          canvas.removeEventListener('pointercancel', onPointerUp);
          canvas.removeEventListener('pointerleave', onPointerLeave);
          canvas.removeEventListener('dblclick', onDblClick);
          canvas.removeEventListener('wheel', onWheel);
          canvas.removeEventListener('keydown', onKeyDown);
          canvas.remove();
        },
      };
}
const __wReg = globalThis[Symbol.for('wodget.lazyAdapterRegister.v1')];
if (typeof __wReg === 'function') __wReg('tile_map', { mountAdapter });
