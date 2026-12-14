//! IndexedDB (ADR-0071, FR-JS-30) against Chrome: `tests/idb/index.html`
//! opens and upgrades databases, writes through key paths, key generators
//! and indexes (unique, multiEntry, compound), reads, walks cursors in all
//! four directions, compares keys of every type, aborts and commits
//! transactions, changes versions with a blocked open, deletes the
//! database, and reads what a worker wrote. Its log ends up in the title.
//!
//! The expected log is Chrome's: `tests/idb` served with
//! `python3 -m http.server 8795 --bind 127.0.0.1` and the page opened in
//! headless Chrome through the DevTools protocol, the title read once set
//! (`--dump-dom` dumps before the test's asynchronous steps finish).

use chrominos_engine::{Page, Viewport};
use chrominos_net::Url;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const CHROME: &str = "types:object:[object IDBFactory]:function:function:function:TypeError | openerr:TypeError:TypeError | pending:pending:InvalidStateError:InvalidStateError:[object IDBOpenDBRequest]:: | open:up:0:2:done:versionchange:true:false:false:ConstraintError:SyntaxError:InvalidAccessError:InvalidAccessError:auto,autoPath,people,plain:id:byEmail,byName,byPair,byTag:false:true:null:[last,first]:true:true:ConstraintError:InvalidAccessError:SyntaxError:auto,autoPath,people,plain:true:ok:done: | db:t1:2:auto,autoPath,people,plain:[object IDBDatabase]:true:4:auto::autoPath:[object DOMStringList] | txerr:InvalidAccessError:NotFoundError:TypeError:InvalidStateError | tx:readwrite:default:auto,autoPath,people,plain:true:[object IDBTransaction]: | commit:complete | writes:DataError:DataError:DataError:DataError:DataCloneError:DataError:DataError:DataError:a1=1:a2=2:a3=3:p4=4:dupkey!ConstraintError:dupemail!ConstraintError:p6=6:au1=1:au2=2:au10=10:au11=11:austr=str:au12=12:au15=15.5:au16=16:auneg=-5:au17=17:ap1=1:ap7=7:ap8=8:plv=v | roerr:ReadOnlyError:ReadOnlyError:ReadOnlyError:TypeError:DataError:NotFoundError:NotFoundError:InvalidStateError:TypeError | reads:g1={id=1,name=ann,email=a@x,tags=[x,y,x],last=Smith,first=Ann}:g99=undef:gk=3:keys=[1,2,3,4,6]:keys2=[2,3]:all1=[{id=1,name=ann,email=a@x,tags=[x,y,x],last=Smith,first=Ann}]:cnt=5:cnt3=3:cnt2=1:iname=[1,3]:inamekey=1:tagy=[1,2]:tagcnt=4:tagall=[1,1,2,4]:pair=[1,3]:email=2:bob=[{id=2,name=bob,email=b@x,tags=[y],last=Jones,first=Bob}]:grange={id=2,name=bob,email=b@x,tags=[y],last=Jones,first=Bob}:struct={d=D5,m=Map{1=a},u=Uint8Array[1.2],b=Blob2text/plain,n=null,nested=[1,[2]],s={}}:order=[-Infinity,-1,0,1e+300,Infinity,D-1,D0,,a,b,v,😀,￿,B,B0.2,B1,[],[1],[1,a],[a],[[]]]:strs=[7,1]:ap=[{v=1,k={id=1}},{k={id=7},v=2},{k={id=8},v=3}]:auk=[-5,1,2,10,11,12,15.5,16,17,str] | done:complete | cursors:next[1/1 2/2 3/3 4/4 6/6 end]:prev[6/6 4/4 3/3 2/2 1/1 end]:name-next[ann/1 ann/3 bob/2 dan/4 fay/6 end]:name-nextunique[ann/1 bob/2 dan/4 fay/6 end]:name-prev[fay/6 dan/4 bob/2 ann/3 ann/1 end]:name-prevunique[fay/6 dan/4 bob/2 ann/1 end]:tag-nextunique[x/1k y/1k z/4k end]:tag-prevunique[z/4k y/1k x/1k end]:range[4/4k 3/3k end]:cont[ann/1 dan/4 fay/6]:contprev[fay/6 ann/3 ann/1]:cpk[ann/1 ann/3 dan/4 fay/6]:adv[1/1 3/3 end]:errs[ann/1 DataError TypeError DataError ReadOnlyError ReadOnlyError 1 next true true InvalidStateError ann/3]:storecpk[1/1 InvalidAccessError end]:dirs TypeError TypeError:mixed[0/0k -1/-1k -Infinity/-Infinityk end] | done:complete | cursorwrites:1/1 2/2 DataError upd=2 3/3 del=undef 4/4 6/6 end:1/1k InvalidStateError end:names [1,2,4,6]:keys [1,2,4,6]:rangedel undef:left [1,2,4]:emails [1,2,4] | done:complete | kr:1:5:true:false:false:true:true:[object IDBKeyRange]:a:undef:true:true:DataError:DataError:DataError:TypeError:TypeError:DataError:[1,[2]] | cmp:-Infinity -1 0 -0 1e+300 Infinity D-1 D0 a aa b 😀 ￿ Uint8Array[] B0.2 B1 B1.0 [] [1] [1,a] [a] [[]]:0:-1:1:DataError:DataError:TypeError:DataError:DataError:DataError:DataError:TypeError | lifecycle:ab-add=18:InvalidStateError:ab-req2 AbortError:db-error AbortError true:db-abort true:ab abort null::gen-after-abort 18:req-error 2 true true:tx-error ConstraintError 3:db-error ConstraintError true:db-abort true:unprevented abort ConstraintError:ConstraintError:db-abort true:thrown abort AbortError:AbortError:InvalidStateError:pending:inactive TransactionInactiveError:ok:NotFoundError:settled complete:done:InvalidStateError:InvalidStateError:commit InvalidStateError:complete:order t1,t3,t2:t2 | versions:db2 2:blocked 2 3:InvalidStateError:up 2 3:NotFoundError:autoPath,people,plain:vcs vc1 2 3,vc2 2 3:db3 3 autoPath,people,plain2 byEmail,byName,byPair:renamed t2:low VersionError:aborted-upgrade AbortError:undef:after 3 autoPath,people,plain2:dbs t1@3:vc4 3 null:deleted 3 null undef true:dbs 0 | worker:done,function,function,[object IDBFactory]:{from=worker,at=D7}";

/// Serves `dir` over HTTP on a free port of 127.0.0.1, uncached.
fn serve(dir: PathBuf) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let dir = dir.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(&stream);
                let mut line = String::new();
                if reader.read_line(&mut line).is_err() {
                    return;
                }
                let mut header = String::new();
                while reader.read_line(&mut header).is_ok_and(|n| n > 2) {
                    header.clear();
                }
                let path = line.split_whitespace().nth(1).unwrap_or("/").split(['?', '#']).next().unwrap_or("/").to_owned();
                let body = (!path.contains("..")).then(|| std::fs::read(dir.join(path.trim_start_matches('/'))).ok()).flatten();
                let mut out = &stream;
                match body {
                    Some(body) => {
                        let _ = write!(
                            out,
                            "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            if path.ends_with(".js") { "text/javascript" } else { "text/html; charset=utf-8" },
                            body.len()
                        );
                        let _ = out.write_all(&body);
                    }
                    None => {
                        let _ = write!(out, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    }
                }
            });
        }
    });
    port
}

#[test]
fn indexed_db_matches_chrome() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/idb");
    let port = serve(dir);
    let url = Url::parse(&format!("http://127.0.0.1:{port}/index.html")).unwrap();
    let mut page = Page::load(&url, Viewport::new(400, 300)).unwrap();
    let end = Instant::now() + Duration::from_secs(60);
    while page.title().is_empty() && Instant::now() < end {
        page.poll_scripts();
        std::thread::sleep(Duration::from_millis(5));
    }
    let title = page.title();
    for (got, want) in title.split(" | ").zip(CHROME.split(" | ")) {
        assert_eq!(got, want, "first differing section");
    }
    assert_eq!(title, CHROME);
}
