function classifyReplayHostAdapter(adapter) {
  return adapter === 'history_watch' ? 1 : (adapter === 'session_info' ? 2 : 0);
}

