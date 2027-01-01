(() => {
  const move = Element.prototype.moveBefore;
  const accepted = document.querySelector("iframe");
  window.acceptedFrame = accepted;
  window.viewerMoves = 0;
  Element.prototype.moveBefore = function(child, before) {
    if (child.contains(accepted)) window.viewerMoves++;
    return move.call(this, child, before);
  };
  return true;
})()
