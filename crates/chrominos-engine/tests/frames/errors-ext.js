// errors.html's external script: functions whose errors and stacks name
// this file.
function extThrow() {
  const e = new Error('from ext');
  throw e;
}
function extError() {
  return (function inner() { return new Error('ext stack'); })();
}
// At its top level, as it runs.
(function () {   throw new SyntaxError('ext top level'); })();
