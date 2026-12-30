-- A job-local data directory. Source loading and TeX's file search never
-- consult this table. The original APIs still handle ordinary TeX inputs.
local root="/texmf-cache"
os.env.TEXMFCACHE=root
local prefix=root.."/"
local host_open,host_attributes=io.open,lfs.attributes
local sub,find,rep,concat=string.sub,string.find,string.rep,table.concat
local floor,min,max=math.floor,math.min,math.max
local type,tostring,select,assert,pairs=type,tostring,select,assert,pairs
local clock=os.time
local file_limit,total_limit,entry_limit=4194304,8388608,256
local used,count=0,0
local entries={[root]={directory=true,size=0}}

-- nil delegates to the original read-only interface. false is a rejected
-- cache path and must never fall through to a host lookup.
local function key(path)
    if type(path)~="string" then return nil end
    if path==root then return root end
    if sub(path,1,#prefix)~=prefix then return nil end
    if #path>1024 or find(path,"\0",1,true) or find(path,"\\",1,true) then return false end
    local parts={root}
    local at=#prefix+1
    while at<=#path do
        local stop=find(path,"/",at,true) or #path+1
        local part=sub(path,at,stop-1)
        if part==".." then return false end
        if part~="" and part~="." then parts[#parts+1]=part end
        at=stop+1
    end
    return concat(parts,"/")
end

local function parent(path)
    return string.match(path,"^(.*)/[^/]+$")
end

local function create(path,directory)
    if not path or path==root then return nil,"invalid cache path" end
    if entries[path] then return nil,"cache entry exists" end
    local dir=entries[parent(path)]
    if not dir or not dir.directory then return nil,"no such cache directory" end
    if count>=entry_limit then return nil,"too many cache entries" end
    local e={directory=directory,size=0,modified=clock(),blocks={},tail={}}
    entries[path]=e
    count=count+1
    return e
end

function lfs.attributes(path,...)
    local p=key(path)
    if p==nil then return host_attributes(path,...) end
    local e=entries[p]
    if not e then return nil,"no such cache entry" end
    local attr=...
    local stamp=e.modified or clock()
    local t={mode=e.directory and "directory" or "file",size=e.size,
        permissions=e.directory and "rwx------" or "rw-------",
        modification=stamp,change=stamp,access=stamp}
    if type(attr)=="table" then
        for k,v in pairs(t) do attr[k]=v end
        return attr
    end
    if attr~=nil then return t[attr] end
    return t
end
function lfs.isdir(path)
    local e=entries[key(path)]
    return e and e.directory or false
end
function lfs.isfile(path) return lfs.attributes(path,"mode")=="file" end
function lfs.mkdir(path)
    local e,err=create(key(path),true)
    if e then return true end
    return nil,err
end
function lfs.dir(path)
    local p=key(path)
    assert(entries[p] and entries[p].directory,"no such cache directory")
    local names={".",".."}
    for child in pairs(entries) do
        if parent(child)==p then names[#names+1]=sub(child,#p+2) end
    end
    table.sort(names)
    local i=0
    return function()
        i=i+1
        return names[i]
    end
end

-- Rebuild the bounded index when deleting a key, so removed names and
-- their storage cannot accumulate over a long sequence of replacements.
local function unlink(path)
    local e=entries[path]
    if not e or path==root then return nil,"invalid cache entry" end
    local keep={}
    for name,item in pairs(entries) do
        if e.directory and parent(name)==path then return nil,"directory not empty" end
        if name~=path then keep[name]=item end
    end
    entries=keep
    count=count-1
    used=used-e.size
    e.deleted=true
    e.blocks,e.tail={},{}
    return true
end
function lfs.rmdir(path)
    if not lfs.isdir(path) then return nil,"no such cache directory" end
    return unlink(key(path))
end
function os.remove(path) return unlink(key(path)) end
function os.rename(old,new)
    local a,b=key(old),key(new)
    local file=entries[a]
    if not file or file.directory or not b or b==root then return nil,"invalid cache filename" end
    if a==b then return true end
    local dir=entries[parent(b)]
    if not dir or not dir.directory then return nil,"no such cache directory" end
    if entries[b] then
        if entries[b].directory then return nil,"destination is a directory" end
        unlink(b)
    end
    local keep={[b]=file}
    for name,item in pairs(entries) do
        if name~=a then keep[name]=item end
    end
    entries=keep
    return true
end

-- Consecutive writes append fragments without copying the whole file.
-- Each full block accounts for at least 1024 bytes, so a final join is
-- also bounded in the worst case of single-byte writes.
local function append(e,part)
    if #part==0 then return end
    local tail=e.tail
    tail[#tail+1]=part
    if #tail==1024 then
        e.blocks[#e.blocks+1]=concat(tail)
        e.tail={}
    end
end

local function contents(e)
    if #e.tail>0 then
        e.blocks[#e.blocks+1]=concat(e.tail)
        e.tail={}
    end
    if #e.blocks>1 then e.blocks={concat(e.blocks)} end
    return e.blocks[1] or ""
end

local modes={r="r",rb="r",w="w",wb="w",a="a",ab="a"}
for _,op in ipairs({"r","w","a"}) do
    for _,suffix in ipairs({"+","+b","b+"}) do modes[op..suffix]=op.."+" end
end

function io.open(path,...)
    local p=key(path)
    if p==nil then return host_open(path,...) end
    if not p then return nil,"invalid cache path" end
    local mode=...
    local spec=modes[mode or "r"]
    if not spec then return nil,"invalid cache open mode" end
    local op=sub(spec,1,1)
    local read,write=op=="r" or #spec==2,op~="r" or #spec==2
    local e=entries[p]
    if not e then
        if op=="r" then return nil,"no such cache file" end
        local err
        e,err=create(p,false)
        if not e then return nil,err end
    end
    if e.directory then return nil,"cache entry is a directory" end
    if op=="w" then
        used=used-e.size
        e.size,e.modified,e.tail,e.blocks=0,clock(),{},{}
    end
    local pos=op=="a" and e.size or 0
    local f={}
    local function check()
        assert(e and not e.deleted,"closed Lua file")
    end
    function f:close()
        assert(e,"closed Lua file")
        e=nil
        return true
    end
    function f:flush()
        check()
        return true
    end
    function f:write(...)
        check()
        if not write then return nil,"read-only cache file" end
        -- Single string writes are common while building a font cache.
        -- Keep their fragment directly, without an argument table or join.
        local n=select("#",...)
        local part=...
        local args
        local length=0
        if n==1 and type(part)=="string" then
            length=#part
        else
            args={...}
            for i=1,n do
                local v=args[i]
                if type(v)=="number" then v=tostring(v) args[i]=v end
                assert(type(v)=="string","expected string or number")
                length=length+#v
            end
        end
        if length==0 then return self end
        local start=op=="a" and e.size or pos
        local size=max(e.size,start+length)
        if size>file_limit or used+size-e.size>total_limit then
            return nil,"cache byte limit exceeded"
        end
        if start<e.size then
            local data=contents(e)
            if args then part=concat(args) end
            e.blocks={sub(data,1,start)..part..sub(data,start+length+1)}
        else
            local gap=start-e.size
            while gap>0 do
                local fill=min(gap,1048576)
                append(e,rep("\0",fill))
                gap=gap-fill
            end
            if args then
                for i=1,n do append(e,args[i]) end
            else
                append(e,part)
            end
        end
        used=used+size-e.size
        e.size=size
        e.modified=clock()
        pos=start+length
        return self
    end
    function f:read(...)
        check()
        if not read then return nil,"write-only cache file" end
        local format=...
        local data=contents(e)
        if format=="a" or format=="*a" then
            local result=sub(data,pos+1)
            pos=max(pos,e.size)
            return result
        end
        if pos>=e.size then return nil end
        if type(format)=="number" then
            assert(format>=0 and format<=file_limit and format==floor(format),"invalid byte count")
            local result=sub(data,pos+1,pos+format)
            pos=pos+#result
            return result
        end
        local keep=format=="L" or format=="*L"
        assert(keep or format==nil or format=="l" or format=="*l","unsupported read format")
        local stop=find(data,"\n",pos+1,true) or e.size+1
        local result=sub(data,pos+1,keep and stop or stop-1)
        pos=min(stop,e.size)
        return result
    end
    function f:lines(...)
        check()
        local format=...
        return function() return self:read(format) end
    end
    function f:seek(...)
        check()
        local origin,offset=...
        local base=({set=0,cur=pos,["end"]=e.size})[origin or "cur"]
        assert(base,"invalid seek origin")
        offset=offset or 0
        if type(offset)~="number" or offset~=floor(offset) or offset < -base or offset>file_limit-base then
            return nil,"invalid cache offset"
        end
        pos=base+offset
        return pos
    end
    return f
end
