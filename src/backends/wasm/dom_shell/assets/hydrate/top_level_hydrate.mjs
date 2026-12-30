
class HydrationMismatchError extends Error {
  constructor(message) {
    super(message);
    this.name = 'HydrationMismatchError';
  }
}

