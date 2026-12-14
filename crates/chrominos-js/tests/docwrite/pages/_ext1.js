log('ext1 ran, x=' + window.x + ', tail=' + !!document.getElementById('tail'));
document.write('<em id=fromext>written by ext1</em>');
log('ext1 sees ' + !!document.getElementById('fromext'));
