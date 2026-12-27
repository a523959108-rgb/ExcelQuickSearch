// The desk, profile and source filter can run concurrently. Keep cancellation
// scoped to the exact request, including when two panels open in one tick.
let sequence = Date.now() * 1000
export function nextScreenId(){return ++sequence}
