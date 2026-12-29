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
tex = {}
setmetatable(tex,{__index=function(_,key)
    if key == "jobname" then return _jobname end
end})
function tex.sprint(...)
    output(0,...)
end
function tex.print(...)
    for i = 1,select("#",...) do
        if i > 1 then emit(0," ") end
        local v = select(i,...)
        output(0,v)
    end
end
local function log(kind,first,...)
    if first == "term and log" or first == "log" or first == "term" then
        output(kind,...)
    else
        output(kind,first,...)
    end
end
texio = {
    write = function(...) log(1,...) end,
    write_nl = function(...) log(2,...) end
}
status = {luatex_version=117, luatex_revision="0"}

-- Each invocation sees the registers and font at its point in the input.
local put = _put
_put = false
local function integer(value,lo,hi)
    assert(type(value) == "number" and value >= lo and value <= hi and
           value == math.floor(value), "integer out of range")
    return math.floor(value)
end

local function registers(base,limit)
    local function get(index)
        local key = base + integer(index,0,32767)
        return _regs[key] or 0
    end
    local function set(first,second,third)
        local global = first == "global"
        local index,value = first,second
        if global then index,value = second,third end
        local key = base + integer(index,0,32767)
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

-- Map the supported callbacks to bits kept with the job's replay state.
local slots = {start_page_number=1, stop_page_number=2, stop_run=4, finish_pdfpage=8}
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
