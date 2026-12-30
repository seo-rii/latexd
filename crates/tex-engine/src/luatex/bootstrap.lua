-- Bindings installed once per job.
do
    local raw,prepare=rawset,_prepare
    function rawset(t,k,v)
        return raw(prepare(t,k,v),k,v)
    end
    -- Reserve before choosing the first key. Then replacing a value
    -- cannot move the next entry to an already visited bucket.
    local rawnext,rawpairs=next,pairs
    local function stable_next(t,k)
        if k==nil then prepare(t) end
        return rawnext(t,k)
    end
    next=stable_next
    function pairs(t)
        local iter,state,k=rawpairs(t)
        if iter==rawnext then iter=stable_next end
        return iter,state,k
    end
end
local byte = _byte
_byte = false
function string.char(...)
    local s = ""
    for i=1,select("#",...) do
        local ch = byte(select(i,...))
        assert(ch, "expected a byte")
        s = s .. ch
    end
    return s
end
local emit = _emit
_emit = false
-- Keep the generator local to a job so replay consumes the same sequence.
do
    local seed=1
    function math.randomseed(n)
        seed=math.floor(assert(tonumber(n),"expected seed")) % 2147483647
        if seed==0 then seed=1 end
    end
    function math.random(...)
        local n=select("#",...)
        assert(n<=2,"wrong number of arguments")
        seed=(seed*48271)%2147483647
        local r=(seed-1)/2147483646
        if n==0 then return r end
        local a,b=...
        if n==1 then a,b=1,a end
        assert(type(a)=="number" and type(b)=="number" and math.floor(a)==a
            and math.floor(b)==b and b>=a and b-a<=2147483646,"invalid random interval")
        return a+math.floor(r*(b-a+1))
    end
end
local function output(kind, ...)
    for i = 1,select("#",...) do
        local v = select(i,...)
        if type(v) == "table" then
            for j = 1,#v do output(kind, v[j]) end
        else
            assert(type(v) == "string" or type(v) == "number", "expected text")
            emit(kind,tostring(v))
        end
    end
end
_G=_ENV
_VERSION="Lua 5.3"
-- Job-local, deterministic elapsed time in TeX ticks.
-- This is a private Lua table. Never read or mutate the host environment.
local environment={PATH=".",TERM="dumb",COLUMNS="80"}
os.env=environment
function os.getenv(name)
    assert(type(name)=="string","expected variable name")
    return environment[name]
end
function os.setenv(name,...)
    local value=...
    assert(type(name)=="string" and name~="" and not string.find(name,"=",1,true),
        "invalid variable name")
    if type(value)=="number" then value=tostring(value) end
    assert(value==nil or type(value)=="string","expected a string")
    environment[name]=value
    return true
end
function os.difftime(a,b) return a-b end
arg={[0]="luatex"}
local ticks=0
function os.clock()
    local now=ticks
    ticks=ticks+1
    return now/65536
end
function os.gettimeofday() return os.time()+os.clock() end
function xpcall(fn,handler,...)
    local function finish(ok,...)
        if ok then return true,... end
        local success,value=pcall(handler,(...))
        if not success then return false,"error in error handling" end
        return false,value
    end
    return finish(pcall(fn,...))
end

pdf = {}
function pdf.getcreationdate()
    return os.date("!D:%Y%m%d%H%M%SZ")
end
local hooks = {}
tex = {luatexversion=117,luatexrevision="0"}
setmetatable(tex,{__index=function(_,key)
    if key == "jobname" then
        if hooks[32] then return hooks[32](_jobname) end
        return _jobname
    end
    if key == "inputlineno" then return _line end
    if key=="catcodetable" then return _cat_table end
end})
local function print_text(kind,...)
    local table_number = ...
    if type(table_number) == "number" and select("#",...) > 1 then
        assert(table_number==-2 or table_number==-1 or table_number==0,
               "unsupported catcode table")
        if table_number==-2 then kind=kind+6 end
        output(kind,select(2,...))
    else
        output(kind,...)
    end
end
function tex.sprint(...) print_text(0,...) end
function tex.print(...) print_text(3,...) end
function tex.write(...) output(6,...) end

local function log(nl,first,...)
    if first=="term" then output(nl and 4 or 5,...)
    elseif first=="log" then output(nl and 8 or 7,...)
    elseif first=="term and log" then output(nl and 2 or 1,...)
    else output(nl and 2 or 1,first,...) end
end
texio = {
    write = function(...) log(false,...) end,
    write_nl = function(...) log(true,...) end
}
status = {luatex_version=117, luatex_revision="0", luatex_engine="luatex", shell_escape=0}
setmetatable(status,{__index=function(_,key)
    if key=="ini_version" then return _ini end
    if key=="kpse_used" then return 1 end
    if key=="safer_option" then return _large_modules and 0 or 1 end
end})

-- Each invocation sees the registers and font at its point in the input.
local query = _texquery
_texquery=false
local native_fonts=_fontloader_enabled
if native_fonts then
    fontloader={}
    function fontloader.info(name)
        if type(name)=="number" then name=tostring(name) end
        assert(type(name)=="string","expected a font filename")
        return query(-11,name)
    end
end
_fontloader_enabled=false
local put = _put
_put = false
local function integer(value,lo,hi)
    assert(type(value) == "number" and value >= lo and value <= hi and
           value == math.floor(value), "integer out of range")
    return math.floor(value)
end

local function registers(base,last,limit,kind)
    local function key_for(index)
        if type(index)=="string" then
            local t=token.create(index)
            assert(t.cmdname==kind and t.index,"expected register name")
            index=t.index
        end
        return base+integer(index,0,last)
    end
    local function get(index)
        local key = key_for(index)
        if _regs[key]==nil then
            _regs[key]=assert(query(-5,key),"cannot read register")
        end
        return _regs[key]
    end
    local function set(first,second,third)
        local global = first == "global"
        local index,value = first,second
        if global then index,value = second,third end
        local key = key_for(index)
        value = integer(value,-limit,limit)
        _regs[key] = value
        put(global and 2 or 1,key,value)
    end
    local proxy = setmetatable({}, {
        __index = function(_,key) return get(key) end,
        __newindex = function(_,key,value) set(key,value) end
    })
    return proxy,get,set
end
tex.count,tex.getcount,tex.setcount = registers(0,32767,2147483647,"assign_int")
tex.dimen,tex.getdimen,tex.setdimen = registers(32768,32767,1073741823,"assign_dimen")
tex.attribute,tex.getattribute,tex.setattribute = registers(65536,65535,2147483647,"assign_attr")
font = {current=function() return _font end}
function font.max() return _fontmax end
function font.read_tfm(name,size)
    assert(type(name)=="string","expected a font name")
    assert(type(size)=="number" and size==math.floor(size),"expected an integer size as second argument")
    if string.sub(name,-4)~=".tfm" then name=name..".tfm" end
    local data=query(-13,name,math.floor(size))
    assert(data,"font loading failed")
    return data
end
function font.id(name)
    assert(type(name)=="string","expected font csname string")
    local t=_changes[name] or query(name)
    if t and t.cmdname=="set_font" then return t.index end
    return -1
end
local function font_info(id)
    id=assert(tonumber(id),"expected a font number")
    if id<1 or id>_fontmax then return nil end
    id=integer(id,1,_fontmax)
    return query(-8,id),id
end
function font.getparameters(id)
    local f=font_info(id)
    return f and f.parameters
end
function font.getfont(id)
    local f,n=font_info(id)
    if not f then return nil end
    -- All returned values belong to Lua. Glyphs of a loaded font are
    -- immutable in TeX, so a saved table can fetch them on demand.
    f.characters=setmetatable({},{
        __index=function(t,c)
            if type(c)~="number" or c<0 or c>1114111 or c~=math.floor(c) then return nil end
            local glyph=query(-9,n,math.floor(c))
            if glyph then rawset(t,c,glyph) end
            return glyph
        end,
        __pairs=function(t)
            local codes=query(-10,n)
            local i=0
            return function()
                i=i+1
                local c=codes[i]
                if c then return c,t[c] end
            end
        end
    })
    return f
end
font.getcopy=font.getfont
font.fonts=setmetatable({},{__index=function(_,id) return font.getfont(id) end})
function font.each()
    local i=0
    return function()
        i=i+1
        if i<=_fontmax then return i,font.getfont(i) end
    end
end

-- Node tables are Lua-owned until written. Only validated fields cross into
-- the engine. No Lua object can point at a freed TeX allocation.
local names = {[12]="glue",[13]="kern",[14]="penalty",[29]="glyph",[41]="temp"}
local ids = {glue=12,kern=13,penalty=14,glyph=29,temp=41}
node = {}
function node.new(kind,subtype)
    local id = ids[kind] or kind
    assert(names[id],"unsupported node type")
    -- A temporary head can anchor a Lua-owned chain. It is never
    -- serialized by node.write or accepted as a TeX list replacement.
    if id==41 then return {id=id} end
    local n = {id=id,subtype=subtype or 0}
    if id==29 then n.font=0 n.char=0
    elseif id==13 then n.kern=0
    elseif id==14 then n.penalty=0
    else n.width=0 n.stretch=0 n.shrink=0 end
    return n
end
function node.copy(n)
    if not n then return nil end
    local copy = node.new(n.id,n.subtype)
    for k,v in pairs(n) do
        if k~="next" and k~="prev" then copy[k]=v end
    end
    return copy
end
function node.free(n)
    local next = n.next
    n.id,n.prev,n.next = nil,nil,nil
    return next
end

function node.flush_list(head)
    while head do head=node.free(head) end
end
function node.copy_list(head,stop)
    local first,last
    while head and head~=stop do
        local n=node.copy(head)
        if last then last.next=n n.prev=last else first=n end
        last=n
        head=head.next
    end
    return first
end
function node.mlist_to_hlist(head,style,penalties)
    assert(head and type(style)=="string" and type(penalties)=="boolean",
           "expected math list, style and penalty flag")
    -- Non-math spacing and penalty nodes survive conversion unchanged.
    local n=head
    while n do
        assert(n.subtype==0 and (n.id==12 or n.id==13 or n.id==14),
               "unsupported math node")
        n=n.next
    end
    return head
end

local function dim(v) return integer(v,-1073741823,1073741823) end
local wide_fonts={}
function node.write(head)
    local n = head
    while n do
        assert(n.subtype==0,"unsupported node subtype")
        if n.id==29 then
            local id=integer(n.font,0,_fontmax)
            local ch=integer(n.char,0,1114111)
            if ch>255 then
                assert(ch<55296 or ch>57343,"invalid Unicode character")
                if not wide_fonts[id] then
                    local f=font_info(id)
                    assert(f and f.encodingbytes==2,"expected a native font")
                    wide_fonts[id]=true
                end
            end
            put(29,id,ch)
        elseif n.id==13 then put(13,dim(n.kern),0)
        elseif n.id==14 then put(14,integer(n.penalty,-2147483647,2147483647),0)
        elseif n.id==12 then put(12,dim(n.width),dim(n.stretch),dim(n.shrink))
        else error("unsupported node type") end
        n = n.next
    end
end

-- Direct operations use the same checked Lua-owned node representation.
node.direct={
    new=node.new, copy=node.copy, free=node.free, write=node.write,
    getid=function(n) return n and n.id end,
    getfield=function(n,k) return n[k] end,
    setfield=function(n,k,v)
        assert(k~="id" and (n[k]~=nil or k=="next" or k=="prev"),"invalid node field")
        n[k]=v
    end
}

-- LuaTeX 1.17 stores protection in the glyph subtype. A character
-- subtype is cleared on protection. A range includes its last node.
local protection
local function set_protection(n,value)
    if protection and protection[n] then
        assert(n.subtype==protection[n],"unsupported change to subtype")
        protection[n]=value
    end
    n.subtype=value
end
local function protect(n)
    if n.id==29 and n.subtype<=256 then
        set_protection(n,n.subtype==1 and 256 or n.subtype+256)
    end
end
local function unprotect(n)
    if n.id==29 and n.subtype>256 then set_protection(n,n.subtype-256) end
end
local function visit(f,n,last)
    while n do
        f(n)
        if n==last then return end
        n=n.next
    end
end
function node.direct.protect_glyphs(n,last) visit(protect,n,last) end
function node.direct.unprotect_glyphs(n,last) visit(unprotect,n,last) end
node.direct.protect_glyph=protect
node.direct.unprotect_glyph=unprotect
node.protect_glyph=protect
node.unprotect_glyph=unprotect
node.protect_glyphs=node.direct.protect_glyphs
node.unprotect_glyphs=node.direct.unprotect_glyphs

-- Map the supported callbacks to bits kept with the job's replay state.
local slots = {start_page_number=1, stop_page_number=2, stop_run=4, finish_pdfpage=8, pre_dump=16,
               process_jobname=32, input_level_string=64,
               pre_linebreak_filter=128, hpack_filter=256, glyph_stream_provider=512, define_font=1024}
callback = {}
function callback.register(name,fn)
    local slot = slots[name]
    assert(slot,"unsupported callback")
    assert(type(fn)=="function" or fn==nil or fn==false,"expected a callback")
    hooks[slot]=fn or false
    -- Only Lua-defined fonts can request externally supplied glyph streams.
    -- Keep the provider in Lua alongside the font resources.
    if slot~=512 then put(3,slot,fn and 1 or 0) end
    return slot
end
function callback.find(name) return hooks[slots[name]] or nil end
function callback.list()
    local result = {}
    for name,slot in pairs(slots) do result[name]=not not hooks[slot] end
    return result
end
-- The engine sends values, never TeX addresses. Keep a pristine copy
-- to detect list surgery or field changes we cannot commit to TeX.
function _list_filter(slot,description,group,size,packing,direction)
    local nodes={}
    -- These glyphs are already shaped. Protection is a local mark
    -- shared by processors within one callback, never a TeX node edit.
    local marks={}
    for i=1,#description do
        local n={}
        for k,v in pairs(description[i]) do n[k]=v end
        nodes[i]=n
        if n.id==29 then marks[n]=n.subtype end
        if i>1 then n.prev=nodes[i-1] n.prev.next=n end
    end
    local head=nodes[1]
    local result
    protection=marks
    if slot==128 then result=hooks[slot](head,group)
    else result=hooks[slot](head,group,size,packing,direction,nil) end
    protection=nil
    assert(result==true or result==head,"unsupported replacement node list")
    local changes={}
    for i=1,#nodes do
        local n,old=nodes[i],description[i]
        assert(n.prev==nodes[i-1] and n.next==nodes[i+1],"unsupported node relink")
        for k,v in pairs(old) do
            if n[k]~=v and not (k=="subtype" and marks[n] and marks[n]==n[k]) then
                local value
                if k=="kern" and old.id==13 then value=dim(n[k])
                elseif k=="penalty" and old.id==14 then value=integer(n[k],-2147483647,2147483647)
                else error("unsupported change to "..k) end
                changes[#changes+1]=i..":"..value
            end
        end
        for k in pairs(n) do
            assert(k=="prev" or k=="next" or old[k]~=nil,"unsupported node field")
        end
        node.setproperty(n,nil)
    end
    if #changes>0 then emit(11,table.concat(changes,";")) end
end
-- A callback can return the requested TFM with extra descriptive
-- metadata. Validate all metrics before letting TeX install the original
-- file. Do not silently discard a changed glyph or a new program.
local function requested_tfm(f,name,size)
    local path=name
    if string.sub(path,-4)~=".tfm" then path=path..".tfm" end
    local original=query(-13,path,size)
    if not original then return false end
    for k,v in pairs(original) do
        if k~="characters" and k~="parameters" and f[k]~=v then return false end
    end
    for k,v in pairs(f) do
        if original[k]==nil and k~="properties" and k~="resources" and k~="shared"
            and k~="embedding" then return false end
    end
    if type(f.parameters)~="table" or type(f.characters)~="table" then return false end
    for k,v in pairs(original.parameters) do
        if f.parameters[k]~=v then return false end
    end
    for k,v in pairs(f.parameters) do
        if original.parameters[k]==nil and k~="size" and k~="units" and k~="factor" then return false end
    end
    for c,glyph in pairs(original.characters) do
        local other=f.characters[c]
        if type(other)~="table" then return false end
        for k,v in pairs(glyph) do if other[k]~=v then return false end end
        for k,v in pairs(other) do if glyph[k]~=v then return false end end
    end
    for c in pairs(f.characters) do if not original.characters[c] then return false end end
    return true
end
function _define_font(name,size,id)
    local f=hooks[1024](name,size,id)
    if f==nil or f==false then return end
    if type(f)=="table" then
        if native_fonts and (f.format=="opentype" or f.format=="truetype") then
            emit(11,f)
            return
        end
        assert(requested_tfm(f,name,size),"unsupported Lua font table")
        emit(11,"tfm")
        return
    end
    assert(type(f)=="number","expected an existing font id or TFM")
    emit(11,tostring(integer(f,0,_fontmax)))
end
function _string_callback(slot,level)
    local value
    if slot==32 then value=hooks[slot](_jobname)
    else value=hooks[slot](level) end
    if value~=nil then
        assert(type(value)=="string","expected a callback string")
        emit(11,value)
    end
end
function _dispatch(slot,...)
    local fn = hooks[slot]
    if fn then fn(...) end
end

local functions = {}
-- Retain the input to load, never interpreter-private closure state.
local chunks,compile,save_slot=_chunks,_compile,_save_slot
_chunks,_compile,_save_slot=false,false,false
local sources,images,handles={},{},{}
local next_image=0
-- Only the current job can resolve an image. Keep the original text,
-- never deserialize a VM function or a native Lua bytecode stream.
function string.dump(f,...)
    assert(sources[f],"expected a text chunk created by load")
    if not handles[f] then
        next_image=next_image+1
        local key=string.char(27).."LD"..next_image
        images[key]=sources[f]
        handles[f]=key
    end
    return handles[f]
end
local function load_text(text,...)
    local name,mode,env=...
    if type(text)~="string" then return nil,"expected Lua source" end
    local image=images[text]
    if mode~=nil and mode~="bt" and mode~=(image and "b" or "t") then
        return nil,"incompatible Lua chunk mode"
    end
    if env~=nil and type(env)~="table" then return nil,"expected a table environment" end
    local scoped=env~=nil and env~=_G
    text=image or text
    local f,err=compile(text,scoped)
    if not f then return nil,err end
    if scoped then
        local inner=f()
        f=function(...) return inner(env,...) end
    end
    sources[f]=text
    return f
end
load=load_text
local bytecode={}
lua = {get_functions_table=function() return functions end}
lua.bytecode=setmetatable({},{
    __index=function(_,i)
        i=integer(i,0,65535)
        if chunks[i] then
            bytecode[i]=assert(load_text(chunks[i]))
            chunks[i]=nil
        end
        return bytecode[i]
    end,
    __newindex=function(_,i,v)
        assert(v==nil or type(v)=="function","expected function")
        i=integer(i,0,65535)
        chunks[i]=nil
        bytecode[i]=v
        if v then save_slot(i,sources[v] or false) else save_slot(i,nil) end
    end
})
function lua.getbytecode(i) return lua.bytecode[i] end
function lua.setbytecode(i,v) lua.bytecode[i]=v end
function _luafunction(slot)
    local fn = functions[slot]
    assert(type(fn)=="function","unregistered Lua function")
    fn(slot)
end

local extras,enable = _extras,_enable
_extras,_enable = false,false
function tex.extraprimitives()
    local names = {}
    for i=1,#extras do names[i]=extras[i] end
    return names
end
function tex.enableprimitives(prefix,names)
    assert(type(prefix)=="string" and type(names)=="table","expected prefix and primitive names")
    for i=1,#names do
        assert(type(names[i])=="string","expected a primitive name")
        enable(prefix,names[i])
    end
end

-- Lua source files are opened by TeX. Module state lives for one job.

function table.insert(t,pos,...)
    local n=#t
    if select("#",...)==0 then t[n+1]=pos return end
    assert(pos>=1 and pos<=n+1,"position out of bounds")
    for i=n,pos,-1 do t[i+1]=t[i] end
    t[pos]=(...)
end
function table.remove(t,pos)
    local n=#t
    pos=pos or n
    if n==0 and pos==0 then return nil end
    assert(pos>=1 and pos<=n+1,"position out of bounds")
    local value=t[pos]
    for i=pos,n-1 do t[i]=t[i+1] end
    t[n]=nil
    return value
end

function table.move(src,first,last,target,...)
    local dst=(...) or src
    first,last,target=integer(first,-2147483647,2147483647),
        integer(last,-2147483647,2147483647),integer(target,-2147483647,2147483647)
    assert(last-first<1048576,"too many elements to move")
    if dst==src and target>first and target<=last then
        for i=last,first,-1 do dst[target+i-first]=src[i] end
    else
        for i=first,last do dst[target+i-first]=src[i] end
    end
    return dst
end

-- Bottom-up merge sort keeps comparisons inside the job's instruction budget.
function table.sort(t,...)
    local before=(...) or function(a,b) return a<b end
    assert(type(before)=="function","expected a comparison function")
    local n=#t
    assert(n<=1048576,"too many elements to sort")
    local src,dst,width=t,{},1
    while width<n do
        for left=1,n,2*width do
            local mid=math.min(n+1,left+width)
            local stop=math.min(n+1,mid+width)
            local a,b=left,mid
            for i=left,stop-1 do
                if b<stop and (a==mid or before(src[b],src[a])) then
                    dst[i]=src[b]
                    b=b+1
                else
                    dst[i]=src[a]
                    a=a+1
                end
            end
        end
        local old=src
        src=dst
        dst=old
        width=width*2
    end
    if src~=t then table.move(src,1,n,1,t) end
end

local source = _source
_source = false
local loaded, preload, loading = {}, {}, {}
package = {loaded=loaded, preload=preload, path="?.lua;?/init.lua",
           config=(os.type=="windows" and "\\" or "/").."\n;\n?\n!\n-\n"}
package.searchers={
    function(name) return preload[name] end,
    function(name) return source(name,1) end
}
function require(name)
    assert(type(name)=="string","expected a module name")
    if loaded[name] then return loaded[name] end
    assert(not loading[name],"recursive require of "..name)
    local f,path
    for i=1,#package.searchers do
        f,path=package.searchers[i](name)
        if type(f)=="function" then break end
    end
    assert(type(f)=="function",path or "module not found")
    loading[name]=true
    local ok,value=pcall(f,name,path)
    loading[name]=false
    if not ok then error(value) end
    if value~=nil then loaded[name]=value end
    if loaded[name]==nil then loaded[name]=true end
    return loaded[name]
end
-- Read optional arguments from the actual argument list. Piccolo may
-- otherwise leave expression temporaries in omitted parameter slots.
function loadfile(path,...)
    local mode,env=...
    if mode~=nil and mode~="t" and mode~="bt" then return nil,"expected text mode" end
    if env~=nil and env~=_G then
        if type(env)~="table" then return nil,"expected a table environment" end
        local bytes,message=source(path,4)
        if not bytes then return nil,message end
        return load_text(bytes,path,"t",env)
    end
    local f,message=source(path,3)
    if f then return f end
    return nil,message
end
function dofile(path)
    local f,message=loadfile(path)
    assert(f,message)
    return f()
end
-- Restrict reads to TeX inputs and Lua source files. Never export an
-- operating-system handle, nor bypass the host's input tracking.
io={}
-- Standard output is routed to TeX. There is no interactive input.
function io.flush() return true end
function io.read() return nil end
function io.write(...)
    output(5,...)
    return io.stdout
end
local function output_stream()
    local stream={}
    function stream:write(...)
        io.write(...)
        return self
    end
    function stream:flush() return true end
    function stream:setvbuf(mode)
        -- TeX receives each write immediately.
        if mode=="no" then return true end
        return nil,"buffered output is unsupported"
    end
    return stream
end
io.stdout=output_stream()
io.stderr=output_stream()
function io.output(...)
    assert((...)==nil,"only TeX output is supported")
    return io.stdout
end
function print(...)
    local parts={}
    for i=1,select("#",...) do
        parts[i]=tostring((select(i,...)))
    end
    output(4,table.concat(parts,"\t"))
end
function io.open(path,...)
    local mode=...
    if mode and mode~="r" and mode~="rb" then return nil,"read-only TeX inputs" end
    local bytes,err=source(path,6)
    if bytes==nil then return nil,err end
    local pos=1
    local f={}
    function f:read(...)
        local format=...
        assert(bytes,"closed Lua file")
        if type(format)=="number" then
            local count=integer(format,0,4194304)
            if pos>#bytes then return nil end
            local result=string.sub(bytes,pos,pos+count-1)
            pos=pos+#result
            return result
        end
        if format=="*a" or format=="a" then
            local result=string.sub(bytes,pos)
            pos=#bytes+1
            return result
        end
        local keep=format=="*L" or format=="L"
        assert(keep or format==nil or format=="*l" or format=="l","unsupported read format")
        if pos>#bytes then return nil end
        local stop=string.find(bytes,"\n",pos,true) or #bytes+1
        local line=string.sub(bytes,pos,keep and stop or stop-1)
        pos=math.min(stop+1,#bytes+1)
        return line
    end
    function f:lines()
        assert(bytes,"closed Lua file")
        return function() return self:read() end
    end
    function f:seek(...)
        local whence,offset=...
        assert(bytes,"closed Lua file")
        local base=({set=0,cur=pos-1,["end"]=#bytes})[whence or "cur"]
        assert(base,"invalid seek origin")
        local nextpos=base+(offset or 0)
        if nextpos<0 or nextpos~=math.floor(nextpos) then return nil,"invalid offset" end
        pos=nextpos+1
        return nextpos
    end
    function f:close()
        assert(bytes,"closed Lua file")
        bytes=nil
        return true
    end
    return f
end
function io.lines(path)
    local file=assert(io.open(path))
    return function()
        local s=file:read()
        if s==nil then file:close() end
        return s
    end
end
lfs={}
function lfs.attributes(path,...)
    local key=...
    local bytes,err=source(path,6)
    if not bytes then return nil,err end
    local attrs={mode="file",size=#bytes}
    if key~=nil then return attrs[key] end
    return attrs
end

kpse = {}
texconfig={}
-- Project files have a case-insensitive fallback in the native host.
-- Configuration and expansions never read the process environment.
local config_values={texmf_casefold_search="1"}
function kpse.var_value(name)
    assert(type(name)=="string","expected a variable name")
    return environment[name] or config_values[name]
end
function kpse.expand_var(input)
    assert(type(input)=="string","expected an expansion string")
    local parts,start={},1
    while true do
        local dollar=string.find(input,"$",start,true)
        if not dollar then break end
        parts[#parts+1]=string.sub(input,start,dollar-1)
        local tail=string.sub(input,dollar+1)
        local name=string.match(tail,"^{([%w_]+)}")
        local endpos=dollar
        if name then endpos=endpos+#name+2
        else
            name=string.match(tail,"^([%w_]+)")
            if name then endpos=endpos+#name end
        end
        parts[#parts+1]=(name and kpse.var_value(name)) or string.sub(input,dollar,endpos)
        start=endpos+1
    end
    parts[#parts+1]=string.sub(input,start)
    return table.concat(parts)
end
-- This job has no host search path. Expansion can enumerate only
-- virtual directories, and readable files still go through the host.
function kpse.expand_path(path)
    local dir=kpse.expand_var(path)
    if dir=="/texmf-cache" or string.sub(dir,1,13)=="/texmf-cache/" then
        if lfs.isdir(dir) then return dir end
    end
    return ""
end
function kpse.readable_file(path)
    if type(path)=="string" and lfs.isfile(path) then return path end
end
-- Only return logical names. A directory on the host is neither a Lua
-- working directory nor a search path that packages may enumerate.
function lfs.currentdir() return "." end
function kpse.show_path(kind)
    assert(type(kind)=="string","expected search format")
    return ""
end
local fontKinds={otf="opentype fonts",otc="opentype fonts",
                 ttf="truetype fonts",ttc="truetype fonts"}
local suffixes={lua=".lua",tex=".tex",tfm=".tfm",
                ["opentype fonts"]=".otf",["truetype fonts"]=".ttf"}
local function find_file(path,kind)
    if type(path)~="string" or not suffixes[kind] then return nil end
    local suffix=string.match(path,"%.([^/.]+)$")
    if not suffix then
        path=path..suffixes[kind]
        suffix=string.sub(suffixes[kind],2)
    end
    local family=fontKinds[string.lower(suffix)]
    if family then
        if family==kind and fontloader and fontloader.info(path) then return path end
        return nil
    end
    if kind=="tfm" and suffix~="tfm" or kind~="tfm" and suffix=="tfm" then return nil end
    if kind~="tex" and kind~="tfm" and kind~="lua" then return nil end
    local found=source(path,kind=="lua" and 2 or 5)
    return found
end
function kpse.find_file(path,...)
    return find_file(path,(...) or "tex")
end
function kpse.lookup(path,...)
    if type(path)~="string" then return nil end
    local options=(...) or {}
    local suffix=string.lower(string.match(path,"%.([^/.]+)$") or "")
    local kind=options.format or fontKinds[suffix] or (suffix=="tfm" and "tfm") or
               (suffix=="lua" and "lua") or "tex"
    return find_file(path,kind)
end

-- This profile lays out horizontal text left to right.
local directions={text=true,body=true,page=true,par=true,line=true,math=true}
function tex.get(name)
    assert(type(name)=="string" and #name<=4096,"expected parameter name")
    if name=="inputlineno" then return _line end
    if name=="catcodetable" then return _cat_table end
    if directions[string.match(name,"^(%a+)direction$")] then return 0 end
    if directions[string.match(name,"^(%a+)dir$")] then return "TLT" end
    local value=query(-12,name)
    return value
end

function tex.getbox(n)
    local b=query(-6,integer(n,0,32767))
    return b
end
function tex.hashtokens()
    local names=assert(query(),"cannot read control sequence names")
    return names
end
function tex.getcatcode(t,c)
    if c==nil then c=t t=_cat_table end
    local code=assert(_changes[t*1114112+c] or query(t,c),"invalid catcode table or character")
    return code
end
token={}
-- An expanded argument can itself call a Lua slot. Stay in this VM and
-- continue the interrupted scan after delivering the nested result.
local function scan(...)
    local value,kind=query(...)
    while value==nil and kind~=nil do
        _luafunction(kind)
        value,kind=query(-7)
    end
    return value,kind
end
function token.scan_string()
    local s=assert(scan(-1),"cannot scan string")
    return s
end
function token.scan_int()
    local n=assert(scan(-2),"cannot scan integer")
    return n
end
function token.scan_keyword(key)
    local result=scan(-3,key)
    assert(result~=nil,"expected a nonempty ASCII keyword")
    return result
end
-- Numeric token construction uses the current catcode table by default.
-- Command IDs exposed by LuaTeX 1.17 token.commands().
local categories={
    [0]="relax","left_brace","right_brace","math_shift","tab_mark","car_ret",
    "mac_param","sup_mark","sub_mark","endv","spacer","letter","other_char",
    "par_end","stop","delim_num","char_num","math_char_num","mark","node","xray",
    "make_box","hmove","vmove","un_hbox","un_vbox","remove_item","hskip","vskip",
    "mskip","kern","mkern","leader_ship","halign","valign","no_align","vrule",
    "hrule","novrule","nohrule","insert","vadjust","ignore_spaces","after_assignment",
    "after_group","partoken_name","break_penalty","start_par","ital_corr","accent",
    "math_accent","discretionary","eq_no","left_right","math_comp","limit_switch",
    "above","math_style","math_choice","non_script","vcenter","case_shift","message",
    "normal","extension","option","lua_function_call","lua_bytecode_call","lua_call",
    "in_stream","begin_group","end_group","omit","ex_space","boundary","radical",
    "super_sub_script","no_super_sub_script","math_shift_cs","end_cs_name","char_ghost",
    "assign_local_box","char_given","math_given","xmath_given","last_item","toks_register",
    "assign_toks","assign_int","assign_attr","assign_dimen","assign_glue","assign_mu_glue",
    "assign_font_dimen","assign_font_int","assign_hang_indent","set_aux","set_prev_graf",
    "set_page_dimen","set_page_int","set_box_dimen","set_tex_shape","set_etex_shape",
    "def_char_code","def_del_code","extdef_math_code","extdef_del_code","def_family",
    "set_math_param","set_font","def_font","register","assign_box_direction",
    "assign_box_dir","assign_direction","assign_dir","combinetoks","advance","multiply",
    "divide","prefix","let","shorthand_def","def_lua_call","read_to_cs","def","set_box",
    "hyph_data","set_interaction","letterspace_font","expand_font","copy_font",
    "set_font_id","undefined_cs","expand_after","no_expand","input","lua_expandable_call",
    "lua_local_call","if_test","fi_or_else","cs_name","convert","variable","feedback",
    "the","top_bot_mark","call","long_call","outer_call","long_outer_call","end_template",
    "dont_expand","glue_ref","shape_ref","box_ref","data"
}
local commands={}
for i=0,#categories do commands[categories[i]]=i end
function token.command_id(name) return commands[name] end
function token.commands()
    local copy={}
    for i=0,#categories do copy[i]=categories[i] end
    return copy
end
function token.biggest_char() return 1114111 end
function token.get_command(t) return t.command end
function token.get_index(t) return t.index end
function token.get_mode(t) return t.mode end
-- Compare token values independently of the Lua tables carrying them.
local token_meta={__eq=function(a,b)
    if a.csname~=nil or b.csname~=nil then return a.csname==b.csname end
    return a.command==b.command and a.mode==b.mode
end}
local register_base={[87]=202200,[88]=333458,[89]=398994,[90]=464569,[91]=71107,[92]=136643}
function token.new(n,cmd)
    n=integer(n,0,1114111)
    cmd=integer(cmd,0,#categories)
    local index=n
    -- Parameter assignments below a register base have no register index.
    local base=register_base[cmd]
    if base then index=n>=base and n-base or nil end
    return setmetatable({command=cmd,cmdname=categories[cmd],mode=n,index=index},token_meta)
end
function token.create(name,...)
    if type(name)=="number" then
        local code=...
        if code==nil then
            code=tex.getcatcode(name)
            if code==0 or code==9 or code==14 or code==15 then code=12 end
        end
        return token.new(name,code)
    end
    assert(type(name)=="string","expected a control sequence name")
    local t=assert(_changes[name] or query(name),"cannot read token")
    t.csname=t.cmdname=="undefined_cs" and "" or name
    return setmetatable(t,token_meta)
end
local function next_token(expand)
    local name,cmd=scan(-4,expand)
    if cmd then return token.new(name,cmd) end
    return token.create(name)
end
function token.scan_token() return next_token(true) end
function token.get_next() return next_token(false) end
function token.is_defined(name)
    return token.create(name).cmdname~="undefined_cs"
end

local bind = _bind
_bind=false
local function define(name,n,cmd,kind,global)
    assert(type(name)=="string" and #name>0 and #name<=4096, "invalid command name")
    bind(name,cmd,n,global)
    _changes[name]={command=cmd,cmdname=kind,mode=n,index=n,csname=name}
end
function token.set_macro(...)
    local table_id,name,text,flag=...
    if type(table_id)=="string" then
        flag=text
        text=name
        name=table_id
        table_id=_cat_table
    end
    table_id=integer(table_id,0,32767)
    assert(type(name)=="string" and #name>0 and #name<=4096,"invalid command name")
    assert(type(text)=="string" and #text<=65536,"expected macro text")
    assert(flag==nil or flag=="global","unsupported macro assignment")
    assert(query(table_id,32),"unknown catcode table")
    bind(name,147,table_id,flag=="global",text)
    _changes[name]={command=147,cmdname="call",csname=name}
end
function token.set_char(name,n,flag)
    define(name,integer(n,0,1114111),82,"char_given",flag=="global")
end
function token.set_lua(name,slot,...)
    local global,protected=false,false
    for i=1,select("#",...) do
        local flag=select(i,...)
        if flag=="global" then global=true
        elseif flag=="protected" then protected=true
        elseif flag~="" then error("unsupported token.set_lua flag") end
    end
    define(name,integer(slot,0,2147418111),protected and 68 or 137,
           protected and "lua_call" or "lua_expandable_call",global)
end

-- A restricted token runner for ordinary let assignments. Definitions stay
-- in the same pending event list as token.set_char and token.set_lua.
local running=false
function tex.runtoks(f)
    assert(not running and type(f)=="function","expected a token producer")
    running=true
    local ok,message=pcall(f)
    running=false
    if not ok then error(message) end
end
function token.put_next(...)
    if running then
        local op,dst,src=...
        assert(select("#",...)==3 and op.cmdname=="let" and op.mode==1 and
               src and (src.command==133 or src.command==82 or
                        src.command==68 or src.command==137),"unsupported token assignment")
        define(dst.csname,src.mode,src.command,src.cmdname,false)
        return
    end
    local items={...}
    if #items==1 and items[1].command==nil then items=items[1] end
    for i=#items,1,-1 do
        local t=items[i]
        if t.csname then
            assert(type(t.csname)=="string" and #t.csname<=4096,"invalid control sequence")
            emit(10,t.csname)
        else
            local cmd=t.command
            if cmd~=82 then cmd=integer(cmd,1,12) end
            assert(cmd~=5 and cmd~=9,"unsupported character token")
            put(6,cmd,integer(t.mode,0,1114111))
        end
    end
end

function tex.setcatcode(a,b,c,d)
    local global=a=="global"
    if global then a,b,c=b,c,d end
    if c==nil then c=b b=a a=_cat_table end
    a=integer(a,0,32767)
    b=integer(b,0,1114111)
    c=integer(c,0,15)
    assert(query(a,b),"invalid catcode table")
    _changes[a*1114112+b]=c
    put(global and 5 or 4,a,b,c)
end
