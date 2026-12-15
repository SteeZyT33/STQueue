"""Offline tests for paired archives. No authenticated calls or live folders."""
import hashlib
import io
import json
import os
from pathlib import Path
import tempfile
import time
import unittest
from unittest.mock import patch
import zipfile
import archive as a

REPO = "example/ci"


def artifact(name, corrupt=False, extra=False):
    out = io.BytesIO()
    package,sums = a.PACKAGES[name]
    with zipfile.ZipFile(out,"w") as z:
        z.writestr(package,b"example")
        sha=hashlib.sha256(b"broken" if corrupt else b"example").hexdigest()
        z.writestr(sums,sha+"  "+package+"\r\n")
        if extra:
            z.writestr("../extra",b"never extracted")
    return out.getvalue()


class TestArchive(unittest.TestCase):
    def setUp(self):
        temp=tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        p=patch.object(a,"ROOT",Path(temp.name).resolve()/"test")
        p.start()
        self.addCleanup(p.stop)
        self.root=a.directory(a.ROOT/"20"/"main",True)
        self.files={}
        self.items=[]
        for id_,name in enumerate(a.PACKAGES,1):
            b=artifact(name)
            self.files[id_]=b
            self.items.append(dict(id=id_,name=name,run=42,sha="a"*40,repo=REPO,rid=20,
                 created=int(time.time())-10*a.DAY,expires=int(time.time())+80*a.DAY,branch="main",
                 bytes=len(b),source="github",stamp="sha256:"+hashlib.sha256(b).hexdigest()))
        self.pair=a.validated(self.items,REPO,20)[42]
        self.gh=a.GitHub(REPO)
        self.gh.get=lambda path,output:output.write(self.files[int(path.split("/")[2])])

    def store(self):
        return a.store_pair(self.gh,self.root,self.pair)

    def test_complete_idempotent_offline(self):
        self.assertTrue(self.store())
        self.assertFalse(self.store())
        report=a.process(dict(op="verify",repo=REPO,rid=20,items=self.items))
        self.assertEqual((report["issues"],report["runs"],len(report["items"])),([],1,2))
        self.assertTrue(all(i["source"]=="archive" and not i["verified"] for i in report["items"]))
        self.assertEqual(report["bytes"],sum(i["bytes"] for i in self.pair))
        self.items[0]["stamp"]="sha256:"+"f"*64
        self.assertEqual(a.process(dict(op="verify",repo=REPO,rid=20,items=self.items))["issues"],[42])

    def test_missing_or_damaged_file_excludes_both(self):
        self.store()
        path=self.root/"42"/a.filename(self.pair[0])
        path.write_bytes(b"truncated")
        with self.assertRaises(ValueError):
            self.store()
        self.assertEqual(path.read_bytes(),b"truncated")
        r=a.inventory(REPO,20,self.root)
        self.assertEqual((r["runs"],r["issues"]),(0,[42]))

    def test_partial_download_never_publishes_a_pair(self):
        self.files[2]=self.files[2][:-3]
        with self.assertRaises(ValueError):
            self.store()
        self.assertEqual(list(self.root.iterdir()),[])

    def test_wrong_github_digest_rejected(self):
        self.pair[0]["stamp"]="sha256:"+"f"*64
        with self.assertRaisesRegex(ValueError,"GitHub SHA"):
            self.store()
        self.assertFalse((self.root/"42").exists())

    def test_bad_inner_digest_and_unsafe_structure(self):
        for args in [dict(corrupt=True),dict(extra=True)]:
            bad=artifact(self.pair[1]["name"],**args)
            self.files[2]=bad
            self.pair[1].update(bytes=len(bad),stamp="sha256:"+hashlib.sha256(bad).hexdigest())
            with self.assertRaises(ValueError):
                self.store()
            self.assertFalse((self.root/"42").exists())

    def test_reject_mixed_young_stale_or_missing(self):
        for key,val in [("run",1),("created",int(time.time())),("rid",21),("branch","release"),
                        ("pr",123),("sha","b"*40),("id",2),("expires",1),("name","../x")]:
            with self.subTest(key=key),self.assertRaises(ValueError):
                a.validated([{**self.items[0],key:val},self.items[1]],REPO,20)
        with self.assertRaises(ValueError):
            a.validated(self.items[:1],REPO,20)

    def test_policy_and_capacity(self):
        self.assertEqual(a.policy(20),{"min_days":7,"max_gib":50})
        (self.root.parent/"policy.json").write_text('{"min_days":14,"max_gib":5}')
        self.assertEqual(a.policy(20)["max_gib"],5)
        with self.assertRaises(ValueError):
            a.capacity(self.root,1,2*a.GIB)
        with patch.object(a.shutil,"disk_usage") as f:
            f.return_value.free=19*a.GIB
            with self.assertRaises(ValueError):
                a.capacity(self.root,50,10)

    def test_protect_tags_other_events_publication_and_reruns(self):
        r=dict(id=42,repository=dict(id=20,full_name=REPO),head_repository=dict(id=20),
               head_sha="a"*40,path=a.FLOW,event="push",head_branch="main",
               status="completed",conclusion="success",run_attempt=1)
        jobs=[dict(status="completed",run_id=42,run_attempt=1,head_sha="a"*40,name=s,
                   conclusion="skipped" if s=="publish" else "success")
              for s in ("linux-amd64","windows-amd64","publish")]
        iso=lambda t:a.dt.datetime.fromtimestamp(t,a.dt.timezone.utc).isoformat()
        uploaded=[dict(id=i["id"],name=i["name"],expired=False,created_at=iso(i["created"]),
                       expires_at=iso(i["expires"]),size_in_bytes=i["bytes"],digest=i["stamp"])
                  for i in self.items]
        def api(path):
            if "/jobs?" in path:
                return dict(total_count=3,jobs=jobs)
            if "/artifacts?" in path:
                return dict(total_count=2,artifacts=uploaded)
            return r
        self.gh.get=api
        self.assertEqual(self.gh.assess(self.pair,set()),"")
        self.assertTrue(self.gh.assess(self.pair,{"a"*40}))
        for key,val in [("event","workflow_dispatch"),("run_attempt",2),("head_sha","c"*40)]:
            with patch.dict(r,{key:val}):
                self.assertTrue(self.gh.assess(self.pair,set()))
        with patch.dict(jobs[-1],{"conclusion":"success"}):
            self.assertTrue(self.gh.assess(self.pair,set()))
        with patch.dict(uploaded[0],{"id":900}):
            with self.assertRaises(ValueError):
                self.gh.assess(self.pair,set())


if __name__=="__main__":
    unittest.main()
