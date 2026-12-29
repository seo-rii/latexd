-- Bindings installed once per job.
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
math.random, math.randomseed = nil, nil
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
function os.gettimeofday() return os.time()+0.0 end
tex = {luatexversion=117,luatexrevision="0"}
setmetatable(tex,{__index=function(_,key)
    if key == "jobname" then return _jobname end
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
end})

-- Each invocation sees the registers and font at its point in the input.
local put = _put
_put = false
local function integer(value,lo,hi)
    assert(type(value) == "number" and value >= lo and value <= hi and
           value == math.floor(value), "integer out of range")
    return math.floor(value)
end

local function registers(base,limit)
    local function key_for(index)
        if type(index)=="string" then
            local t=token.create(index)
            local kind=base==0 and "assign_int" or "assign_dimen"
            assert(t.cmdname==kind and t.index,"expected register name")
            index=t.index
        end
        return base+integer(index,0,32767)
    end
    local function get(index)
        local key = key_for(index)
        return _regs[key] or 0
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
tex.count,tex.getcount,tex.setcount = registers(0,2147483647)
tex.dimen,tex.getdimen,tex.setdimen = registers(32768,1073741823)
font = {current=function() return _font end}

-- Node tables are Lua-owned until written. Only validated fields cross into
-- the engine. No Lua object can point at a freed TeX allocation.
local names = {[12]="glue",[13]="kern",[14]="penalty",[29]="glyph"}
local ids = {glue=12,kern=13,penalty=14,glyph=29}
node = {}
function node.id(name) return ids[name] end
function node.type(id) return names[id] end
function node.new(kind,subtype)
    local id = ids[kind] or kind
    assert(names[id],"unsupported node type")
    local n = {id=id,subtype=subtype or 0}
    if id==29 then n.font=0 n.char=0
    elseif id==13 then n.kern=0
    elseif id==14 then n.penalty=0
    else n.width=0 n.stretch=0 n.shrink=0 end
    return n
end
function node.copy(n)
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
function node.write(head)
    local n = head
    while n do
        assert(n.subtype==0,"unsupported node subtype")
        if n.id==29 then
            put(29,integer(n.font,0,_fontmax),integer(n.char,0,255))
        elseif n.id==13 then put(13,dim(n.kern),0)
        elseif n.id==14 then put(14,integer(n.penalty,-2147483647,2147483647),0)
        elseif n.id==12 then put(12,dim(n.width),dim(n.stretch),dim(n.shrink))
        else error("unsupported node type") end
        n = n.next
    end
end

-- Direct operations use the same checked Lua-owned node representation.
function node.subtype(name)
    return ({late_lua=8,user_defined=9})[name]
end
node.direct={
    new=node.new, copy=node.copy, free=node.free, write=node.write,
    getid=function(n) return n.id end,
    getfield=function(n,k) return n[k] end,
    setfield=function(n,k,v)
        assert(k~="id" and (n[k]~=nil or k=="next" or k=="prev"),"invalid node field")
        n[k]=v
    end
}

-- Map the supported callbacks to bits kept with the job's replay state.
local slots = {start_page_number=1, stop_page_number=2, stop_run=4, finish_pdfpage=8, pre_dump=16}
local hooks = {}
callback = {}
function callback.register(name,fn)
    local slot = slots[name]
    assert(slot,"unsupported callback")
    assert(type(fn)=="function" or fn==nil or fn==false,"expected a callback")
    hooks[slot]=fn or false
    put(3,slot,fn and 1 or 0)
    return slot
end
function callback.find(name) return hooks[slots[name]] or nil end
function callback.list()
    local result = {}
    for name,slot in pairs(slots) do result[name]=not not hooks[slot] end
    return result
end
function _dispatch(slot,...)
    local fn = hooks[slot]
    if fn then fn(...) end
end

local functions = {}
lua = {get_functions_table=function() return functions end}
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

local source = _source
_source = false
local loaded, preload, loading = {}, {}, {}
package = {loaded=loaded, preload=preload, path="?.lua;?/init.lua"}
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
function loadfile(path,mode,env)
    if (mode~=nil and mode~="t" and mode~="bt") or env~=nil then
        return nil,"only Lua text with the job environment is supported"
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
-- Limit reads to the same source files as loadfile. Never export an
-- operating-system handle, nor bypass the host's input tracking.
io={}
function io.open(path,mode)
    if mode and mode~="r" and mode~="rb" then return nil,"read-only Lua sources" end
    local bytes,err=source(path,4)
    if bytes==nil then return nil,err end
    local pos=1
    local f={}
    function f:read(format)
        assert(bytes,"closed Lua file")
        if format=="*a" or format=="a" then
            local result=string.sub(bytes,pos)
            pos=#bytes+1
            return result
        end
        assert(format==nil or format=="*l" or format=="l","unsupported read format")
        if pos>#bytes then return nil end
        local stop=string.find(bytes,"\n",pos,true) or #bytes+1
        local line=string.sub(bytes,pos,stop-1)
        pos=stop+1
        return line
    end
    function f:close()
        assert(bytes,"closed Lua file")
        bytes=nil
        return true
    end
    return f
end
lfs={}
function lfs.attributes(path,key)
    local bytes,err=source(path,4)
    if not bytes then return nil,err end
    local attrs={mode="file",size=#bytes}
    if key~=nil then return attrs[key] end
    return attrs
end

kpse = {}
function kpse.find_file(path,kind)
    if kind~=nil and kind~="lua" and kind~="tex" then return nil end
    local found=source(path,2)
    return found
end

-- Basic string and integer conversions for TeX modules.
function string.format(pattern,...)
    assert(type(pattern)=="string", "expected a format string")
    local result, i, nextarg="",1,1
    while i<=#pattern do
        local c=string.sub(pattern,i,i)
        if c~="%" then
            result=result..c
        else
            i=i+1
            local op=string.sub(pattern,i,i)
            if op=="%" then
                result=result..op
            else
                assert(nextarg<=select("#",...), "missing format argument")
                local v=select(nextarg,...)
                nextarg=nextarg+1
                if op=="s" then result=result..tostring(v)
                elseif op=="c" then result=result..string.char(v)
                elseif op=="d" or op=="i" then
                    assert(type(v)=="number" and v==math.floor(v),"expected an integer")
                    result=result..tostring(math.floor(v))
                else error("unsupported string.format conversion: %"..op) end
            end
        end
        i=i+1
    end
    return result
end

local query = _texquery
_texquery=false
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
function token.scan_string()
    local s=assert(query(-1),"cannot scan string")
    return s
end
function token.scan_int()
    local n=assert(query(-2),"cannot scan integer")
    return n
end
function token.scan_keyword(key)
    local result=query(-3,key)
    assert(result~=nil,"expected a nonempty ASCII keyword")
    return result
end
-- Numeric token construction uses the current catcode table by default.
local categories={"left_brace","right_brace","math_shift","tab_mark",
                  "car_ret","mac_param","sup_mark","sub_mark","endv",
                  "spacer","letter","other_char","par_end","stop","delim_num"}
local commands={
    relax=0,lua_function_call=66,lua_call=68,char_given=82,math_given=83,
    last_item=85,toks_register=86,assign_toks=87,assign_int=88,assign_attr=89,
    assign_dimen=90,assign_glue=91,assign_mu_glue=92,register=111,let=121,
    def_lua_call=123,undefined_cs=133,lua_expandable_call=137,convert=142,
    the=145,call=147,long_call=148,outer_call=149,long_outer_call=150
}
for i=1,15 do commands[categories[i]]=i end
function token.command_id(name) return commands[name] end
function token.new(n,cmd)
    n=integer(n,0,1114111)
    cmd=integer(cmd,0,15)
    return {command=cmd,cmdname=categories[cmd] or "relax",mode=n,index=n}
end
function token.create(name)
    if type(name)=="number" then return token.new(name,tex.getcatcode(name)) end
    assert(type(name)=="string","expected a control sequence name")
    local t=assert(_changes[name] or query(name),"cannot read token")
    t.csname=t.cmdname=="undefined_cs" and "" or name
    return t
end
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
    for i=1,select("#",...) do
        local t=select(i,...)
        assert(t.command==12 and t.mode~=32 or t.command==10 and t.mode==32,
               "expected literal character tokens")
        tex.write(utf8.char(t.mode))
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
