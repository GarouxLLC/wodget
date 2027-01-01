observe(notice) {
  // Test only. Retain one bit from the broker's physical cleanup receipt.
  if (notice.status === "disposed" && notice.closed && notice.dropIndex === 0 &&
      notice.cleanup?.physical === 0 && notice.cleanup.idle === true) {
    sessionStorage.setItem("review-cleanup", "idle");
  }
}
