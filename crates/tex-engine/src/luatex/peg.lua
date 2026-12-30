-- Byte-oriented parsing expressions. Successful matches return the next
-- byte offset. A failed branch discards any captures it produced.
-- Lua code uses type() to distinguish a pattern from a rule table.
-- Internally the pattern still uses a Lua table for its matcher.
local type,metatable,rawset=type,getmetatable,rawset
local mt={}
function _G.type(v)
    local t=type(v)
    if t=="table" and metatable(v)==mt then return "userdata" end
    return t
end
mt.__index=mt
local function pattern(f) return setmetatable({run=f},mt) end
local function truncate(c,n)
    for i=#c,n+1,-1 do c[i]=nil end
end
local function capture(c,a,b,value)
    assert(#c<131072,"too many captures")
    c[#c+1]={a,b,value}
end
local function P(v)
    if type(v)=="table" and getmetatable(v)==mt then return v end
    if type(v)=="string" then
        return pattern(function(s,i)
            if string.sub(s,i,i+#v-1)==v then return i+#v end
        end)
    elseif type(v)=="number" and v==math.floor(v) then
        return pattern(function(s,i)
            if v>=0 then
                if v<=#s-i+1 then return i+v end
            elseif #s-i+1 < -v then return i end
        end)
    elseif type(v)=="boolean" then
        return pattern(function(s,i) if v then return i end end)
    end
    if type(v)=="table" then
        -- Install the array entry before hashing the named rules. A
        -- grammar can enumerate those keys in any order.
        local rules={}
        local first=v[1]
        if type(first)=="string" or type(first)=="number" then
            rules[1]=lpeg.V(first)
        elseif first~=nil then
            rules[1]=P(first)
        end
        for key,rule in pairs(v) do
            if key~=1 then rawset(rules,key,P(rule)) end
        end
        assert(rules[1],"grammar needs a start rule")
        return pattern(function(s,i,c)
            local old=c.grammar
            c.grammar=rules
            local j=rules[1].run(s,i,c)
            c.grammar=old
            return j
        end)
    end
    if type(v)=="function" then return lpeg.Cmt(P(true),v) end
    error("unsupported pattern")
end
function mt.__mul(a,b)
    a,b=P(a),P(b)
    return pattern(function(s,i,c)
        local n=#c
        local j=a.run(s,i,c)
        if j then j=b.run(s,j,c) end
        if j then return j end
        truncate(c,n)
    end)
end
function mt.__add(a,b)
    a,b=P(a),P(b)
    return pattern(function(s,i,c)
        local n=#c
        local j=a.run(s,i,c)
        if j then return j end
        truncate(c,n)
        return b.run(s,i,c)
    end)
end
function mt.__pow(a,k)
    assert(type(k)=="number" and math.floor(k)==k,"expected integer exponent")
    a=P(a)
    return pattern(function(s,i,c)
        local count,n=0,#c
        while k>=0 or count < -k do
            local j=a.run(s,i,c)
            if not j then break end
            assert(j>i or k<0,"empty repetition")
            i,count=j,count+1
        end
        if count>=k then return i end
        truncate(c,n)
    end)
end
-- Lookahead never publishes captures, even when the test succeeds.
local function predicate(v,positive)
    local a=P(v)
    return pattern(function(s,i,c)
        local n=#c
        local j=a.run(s,i,c)
        truncate(c,n)
        if (j~=nil)==positive then return i end
    end)
end
function mt.__unm(a) return predicate(a,false) end
function mt.__len(a) return predicate(a,true) end
function mt.__sub(a,b) return mt.__mul(predicate(b,false),a) end
lpeg={P=P}
function lpeg.type(v)
    if type(v)=="table" and getmetatable(v)==mt then return "pattern" end
end
function lpeg.V(key)
    assert(key~=nil,"expected rule name")
    return pattern(function(s,i,c)
        local rule=assert(c.grammar and c.grammar[key],"undefined grammar rule")
        local depth=c.depth or 0
        assert(depth<128,"grammar recursion limit exceeded")
        c.depth=depth+1
        local j=rule.run(s,i,c)
        c.depth=depth
        return j
    end)
end
function lpeg.Cp()
    return pattern(function(_,i,c)
        capture(c,i,i,i)
        return i
    end)
end
function lpeg.R(...)
    local set={}
    for k=1,select("#",...) do
        local range=select(k,...)
        assert(type(range)=="string" and #range==2,"expected a two-byte range")
        for b=string.byte(range,1),string.byte(range,2) do set[b]=true end
    end
    return pattern(function(s,i)
        if i<=#s and set[string.byte(s,i)] then return i+1 end
    end)
end
function lpeg.S(chars)
    local set={}
    for i=1,#chars do set[string.byte(chars,i)]=true end
    return pattern(function(s,i)
        if i<=#s and set[string.byte(s,i)] then return i+1 end
    end)
end
function lpeg.Cc(value)
    return pattern(function(s,i,c)
        capture(c,i,i,value)
        return i
    end)
end
local function collect(v,mode)
    local a=P(v)
    return pattern(function(s,i,c)
        local n=#c
        local j=a.run(s,i,c)
        if not j then truncate(c,n) return end
        if mode=="table" then
            local t={}
            local index=0
            for k=n+1,#c do
                local cell=c[k]
                if cell.name~=nil then rawset(t,cell.name,cell[3])
                else
                    index=index+1
                    t[index]=cell[3]
                end
            end
            truncate(c,n)
            capture(c,i,j,t)
        elseif mode=="substitute" then
            local parts,pos={},i
            for k=n+1,#c do
                local cell=c[k]
                parts[#parts+1]=string.sub(s,pos,cell[1]-1)
                parts[#parts+1]=cell[3]
                pos=cell[2]
            end
            parts[#parts+1]=string.sub(s,pos,j-1)
            truncate(c,n)
            capture(c,i,j,table.concat(parts))
        elseif mode=="group" and #c>n then
            c[n+1][1],c[#c][2],c[n+1].last=i,j,#c
        else
            assert(#c<131072,"too many captures")
            table.insert(c,n+1,{i,j,string.sub(s,i,j-1)})
        end
        return j
    end)
end
function lpeg.Ct(v) return collect(v,"table") end
function lpeg.C(v) return collect(v,"simple") end
function lpeg.Cg(v,...)
    local name=...
    local a=collect(v,"group")
    if name==nil then return a end
    return pattern(function(s,i,c)
        local n=#c
        local j=a.run(s,i,c)
        if not j then return end
        local group={}
        for k=n+1,#c do group[k-n]=c[k][3] end
        group.n=#c-n
        truncate(c,n)
        capture(c,i,j,group[1])
        c[n+1].name=name
        c[n+1].group=group
        return j
    end)
end
function lpeg.Cb(name)
    assert(name~=nil,"expected group name")
    return pattern(function(_,i,c)
        for k=#c,1,-1 do
            if c[k].name==name then
                local g=c[k].group
                for b=1,g.n do capture(c,i,i,g[b]) end
                return i
            end
        end
        error("missing back capture")
    end)
end
function lpeg.Cs(v) return collect(v,"substitute") end
local function values(c,i,last)
    last=last or #c
    while i<=last and c[i].name~=nil do i=i+1 end
    if i<=last then return c[i][3],values(c,i+1,last) end
end
-- A function capture receives the captures of its operand, or the
-- entire match when there were no captures.
function mt.__div(a,f)
    local kind=type(f)
    assert(kind=="function" or kind=="string" or kind=="table" or
        (kind=="number" and f>=0 and f==math.floor(f)),"invalid capture replacement")
    a=P(a)
    return pattern(function(s,i,c)
        local n=#c
        local j=a.run(s,i,c)
        if not j then truncate(c,n) return end
        local function replace(...)
            truncate(c,n)
            for k=1,select("#",...) do capture(c,i,j,select(k,...)) end
        end
        local function item(k)
            if k==0 or (#c==n and k==1) then return string.sub(s,i,j-1) end
            assert(n+k<=#c,"missing capture")
            return c[n+k][3]
        end
        if kind=="number" then
            if f==0 then truncate(c,n) else replace(item(f)) end
        elseif kind=="table" then
            local v=f[item(1)]
            if v==nil then truncate(c,n) else replace(v) end
        elseif kind=="string" then
            local parts,at={},1
            while at<=#f do
                local k=string.find(f,"%",at,true)
                if not k then break end
                parts[#parts+1]=string.sub(f,at,k-1)
                local ch=string.sub(f,k+1,k+1)
                local number=tonumber(ch)
                parts[#parts+1]=number and item(number) or ch
                at=k+2
            end
            parts[#parts+1]=string.sub(f,at)
            replace(table.concat(parts))
        elseif #c==n then replace(f(string.sub(s,i,j-1)))
        else
            assert(#c-n<=128,"too many capture arguments")
            replace(f(values(c,n+1)))
        end
        return j
    end)
end
function lpeg.Cmt(a,f)
    a=P(a)
    assert(type(f)=="function","expected match-time function")
    return pattern(function(s,i,c)
        local n=#c
        local j=a.run(s,i,c)
        if not j then truncate(c,n) return end
        local function finish(pos,...)
            truncate(c,n)
            if not pos then return end
            if pos==true then pos=j end
            assert(type(pos)=="number" and math.floor(pos)==pos and pos>=j and pos<=#s+1,
                   "invalid match-time position")
            for k=1,select("#",...) do capture(c,i,pos,select(k,...)) end
            return pos
        end
        if #c==n then return finish(f(s,j,string.sub(s,i,j-1))) end
        assert(#c-n<=128,"too many capture arguments")
        return finish(f(s,j,values(c,n+1)))
    end)
end
function lpeg.Carg(k)
    assert(type(k)=="number" and k>=1 and k<=128 and math.floor(k)==k,"invalid capture argument")
    return pattern(function(_,i,c)
        assert(k<=c.count,"missing capture argument")
        capture(c,i,i,c.args[k])
        return i
    end)
end
function lpeg.Cf(a,f)
    a=P(a)
    assert(type(f)=="function","expected a fold function")
    return pattern(function(s,i,c)
        local n=#c
        local j=a.run(s,i,c)
        if not j then truncate(c,n) return end
        assert(#c>n,"fold needs a first capture")
        local acc=c[n+1][3]
        local k=(c[n+1].last or (n+1))+1
        while k<=#c do
            local last=c[k].last or k
            assert(last-k<128,"too many fold arguments")
            acc=f(acc,values(c,k,last))
            k=last+1
        end
        truncate(c,n)
        capture(c,i,j,acc)
        return j
    end)
end
function lpeg.match(v,s,start,...)
    local i=start or 1
    if i<0 then i=#s+i+1 end
    i=math.max(1,math.min(#s+1,i))
    local c={args={...},count=select("#",...)}
    local j=P(v).run(s,i,c)
    if not j then return nil end
    local first=1
    while first<=#c and c[first].name~=nil do first=first+1 end
    if first>#c then return j end
    assert(#c<=128,"too many capture results")
    return values(c,first)
end
mt.match=lpeg.match
package.loaded.lpeg=lpeg
