-- Byte-oriented parsing expressions. Successful matches return the next
-- byte offset. A failed branch discards any captures it produced.
local mt={}
mt.__index=mt
local function pattern(f) return setmetatable({run=f},mt) end
local function truncate(c,n)
    for i=#c,n+1,-1 do c[i]=nil end
end
local function capture(c,a,b,value)
    assert(#c<4096,"too many captures")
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
lpeg={P=P}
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
        if mode=="substitute" then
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
            c[n+1][1],c[#c][2]=i,j
        else
            assert(#c<4096,"too many captures")
            table.insert(c,n+1,{i,j,string.sub(s,i,j-1)})
        end
        return j
    end)
end
function lpeg.C(v) return collect(v,"simple") end
function lpeg.Cg(v,name)
    assert(name==nil,"named captures are unsupported")
    return collect(v,"group")
end
function lpeg.Cs(v) return collect(v,"substitute") end
local function values(c,i)
    if i<=#c then return c[i][3],values(c,i+1) end
end
-- A function capture receives the captures of its operand, or the
-- entire match when there were no captures.
function mt.__div(a,f)
    assert(type(f)=="function","expected capture function")
    a=P(a)
    return pattern(function(s,i,c)
        local n=#c
        local j=a.run(s,i,c)
        if not j then truncate(c,n) return end
        local function replace(...)
            truncate(c,n)
            for k=1,select("#",...) do capture(c,i,j,select(k,...)) end
        end
        if #c==n then replace(f(string.sub(s,i,j-1)))
        else
            assert(#c-n<=128,"too many capture arguments")
            replace(f(values(c,n+1)))
        end
        return j
    end)
end
function lpeg.match(v,s,start)
    local i=start or 1
    if i<0 then i=#s+i+1 end
    i=math.max(1,math.min(#s+1,i))
    local c={}
    local j=P(v).run(s,i,c)
    if not j then return nil end
    if #c==0 then return j end
    assert(#c<=128,"too many capture results")
    return values(c,1)
end
mt.match=lpeg.match
package.loaded.lpeg=lpeg
