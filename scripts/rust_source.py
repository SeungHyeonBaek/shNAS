"""Small lexer for counting production Rust patterns without counting test items.
This is not a semantic security verifier. Behavioral tests remain mandatory.
"""
import re

def mask_literals(text):
    out=list(text);i=0;n=len(text)
    def mask(a,b):
        out[a:b]=['\n' if c=='\n' else ' ' for c in text[a:b]]
    while i<n:
        if text.startswith('//',i):
            end=text.find('\n',i);end=n if end<0 else end;mask(i,end);i=end;continue
        if text.startswith('/*',i):
            j=i+2;depth=1
            while j<n and depth:
                if text.startswith('/*',j):depth+=1;j+=2
                elif text.startswith('*/',j):depth-=1;j+=2
                else:j+=1
            mask(i,j);i=j;continue
        raw=re.match(r'(?:b|c)?r(\#{0,255})"',text[i:]) if text[i] in 'brc' else None
        if raw:
            close='"'+raw.group(1);end=text.find(close,i+raw.end());end=n if end<0 else end+len(close)
            mask(i,end);i=end;continue
        if text[i]=='"':
            j=i+1
            while j<n:
                if text[j]=='\\':j+=2
                elif text[j]=='"':j+=1;break
                else:j+=1
            mask(i,min(j,n));i=j;continue
        if text[i]=="'":
            char=re.match(r"'(?:\\(?:u\{[0-9a-fA-F_]+\}|x[0-9a-fA-F]{2}|.)|[^'\\\n])'",text[i:])
            if char:mask(i,i+char.end());i+=char.end();continue
        i+=1
    return ''.join(out)

def without_test_items(text):
    masked=mask_literals(text);out=list(masked)
    attr=re.compile(r'#\s*\[\s*(?:cfg\s*\(\s*test\s*\)|(?:tokio\s*::\s*)?test(?:\([^\]]*\))?)\s*\]')
    for match in attr.finditer(masked):
        a=match.start();brace=masked.find('{',match.end());semi=masked.find(';',match.end())
        if semi>=0 and (brace<0 or semi<brace):end=semi+1
        elif brace>=0:
            end=brace+1;depth=1
            while end<len(masked) and depth:
                depth+=(masked[end]=='{')-(masked[end]=='}');end+=1
            if depth:raise ValueError('unbalanced-test-item')
        else:raise ValueError('test-item-body-not-found')
        out[a:end]=['\n' if c=='\n' else ' ' for c in masked[a:end]]
    return ''.join(out)

def direct_open_count(text,test_only=False):
    return 0 if test_only else len(re.findall(r'\bdb\s*::\s*open\s*\(',without_test_items(text)))

if __name__=='__main__':
    import unittest
    class Tests(unittest.TestCase):
        def test_trailing_production_is_not_lost(self):
            text='fn a(){db::open(x);}\n#[cfg(test)] mod tests {fn t(){db::open(y);}}\nfn b(){db::open(z);}'
            self.assertEqual(direct_open_count(text),2)
        def test_comments_strings_raw_strings_and_characters(self):
            text='fn a(){ /* db::open(x); */ let x=r###"{db::open(y);}"###; let c=\'}\'; db::open(z);}'
            self.assertEqual(direct_open_count(text),1)
        def test_lifetime_and_test_helper(self):
            text="#[cfg(test)] pub fn helper<'a>() {db::open(x);}\nfn a<'a>() {db::open(y);}"
            self.assertEqual(direct_open_count(text),1)
        def test_test_only_file(self):
            self.assertEqual(direct_open_count('fn helper(){db::open(x);}',True),0)
    unittest.main()
