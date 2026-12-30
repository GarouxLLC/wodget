          scene = v || { points: [], selected: '' };
          active = Math.max(0, (scene.points || []).findIndex((p) => p.id === scene.selected));
          if (hoverIdx >= (scene.points || []).length) hoverIdx = -1;
