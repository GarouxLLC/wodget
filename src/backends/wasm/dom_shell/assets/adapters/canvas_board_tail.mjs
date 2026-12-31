          if (!initializedCam && nodes.length > 0) {
            fitView();
            initializedCam = true;
          }
          if (scene.command_seq !== lastCmdSeq && scene.command) {
            lastCmdSeq = scene.command_seq;
            closeInlineEditor(true);
            if (scene.command === 'fit_view') fitView();
            else if (scene.command === 'zoom_in') zoomAt(1.25, width / 2, height / 2);
            else if (scene.command === 'zoom_out') zoomAt(1 / 1.25, width / 2, height / 2);
            else if (scene.command === 'reset') { cam = { tx: 60, ty: 60, scale: 1 }; }
          }
          updateCursor();
          draw();
        },
        dispose() {
          live = false;
          closeInlineEditor(false);
          if (rafId) cancelAnimationFrame(rafId);
          ro.disconnect();
          canvas.removeEventListener('pointerdown', onPointerDown);
          canvas.removeEventListener('pointermove', onPointerMove);
          canvas.removeEventListener('pointerup', onPointerUp);
          canvas.removeEventListener('pointercancel', onPointerUp);
          canvas.removeEventListener('pointerleave', onPointerLeave);
          canvas.removeEventListener('dblclick', onDblClick);
          canvas.removeEventListener('wheel', onWheel);
          canvas.removeEventListener('keydown', onKeyDown);
          wrap.remove();
        },
      };
}
const __wReg = globalThis[Symbol.for('wodget.lazyAdapterRegister.v1')];
if (typeof __wReg === 'function') __wReg('canvas_board', { mountAdapter });
