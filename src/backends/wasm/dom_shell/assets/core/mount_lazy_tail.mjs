        } catch (mountErr) {
          recordError('adapter_mount_failed', String(mountErr && mountErr.message || mountErr));
          throw mountErr;
        }
        loadState = 'ready';
        if (el && el.dataset) {
          el.dataset.wodgetAdapterState = 'ready';
          delete el.dataset.wodgetAdapterError;
        }
        if (hasPending && real && typeof real.update === 'function') {
          const scene = pendingScene;
          pendingScene = null;
          hasPending = false;
          try {
            real.update(scene);
          } catch (updErr) {
            recordError('adapter_update_failed', String(updErr && updErr.message || updErr));
            throw updErr;
          }
        }
      }).catch((err) => {
        loadState = 'failed';
        stats.adapterLoadFailures += 1;
        const msg = String(err && err.message || err);
        if (!disposed && el && el.dataset) {
          el.dataset.wodgetAdapterState = 'error';
          el.dataset.wodgetAdapterError = msg;
        }
        throw err;
      });
      trackAdapterLoad(loadPromise);
    }
    startLoad();
    return {
      update(scene) {
        if (disposed) return;
        if (loadState === 'ready' && real && typeof real.update === 'function') {
          real.update(scene);
        } else {
          hasPending = true;
          pendingScene = scene;
          if (loadState === 'failed' || loadState === 'idle') {
            startLoad();
          }
        }
      },
      dispose() {
        disposed = true;
        loadState = 'disposed';
        hasPending = false;
        pendingScene = null;
        if (el && el.dataset) {
          delete el.dataset.wodgetAdapterState;
          delete el.dataset.wodgetAdapterError;
        }
        if (real && typeof real.dispose === 'function') {
          try { real.dispose(); } catch {}
        }
        real = null;
      },
    };
  }

  function releaseAdapters(){
    try { cancelDragSession(); } catch {}
    dragAdapter = null;
    dragAdapterLoading = false;
    pendingDragBindings.length = 0;
    lazyAdapterPromises.clear();
    lazyAdapterRetrySeq.clear();
    pendingAdapterLoads.clear();
    mountAdapterError = null;
  }
