-- LuaTeX's unsigned, 32-bit view of Lua 5.3 integers.
local bits = {}
local mask = 0xffffffff
local sign = 0x80000000
local select, assert, type, tonumber = select, assert, type, tonumber
local tointeger, numtype = math.tointeger, math.type

local function integer(x)
    if type(x)=="string" then x=tonumber(x) end
    local n=tointeger(x)
    assert(n and not (numtype(x)=="float" and x>=9223372036854775808.0),
           "bit32 expected an integer")
    return n
end

local function band(...)
    local args, result={...}, mask
    for i=1,select("#",...) do result=result & integer(args[i]) end
    return result
end
bits.band=band
function bits.btest(...) return band(...)~=0 end
function bits.bor(...)
    local args, result={...}, 0
    for i=1,select("#",...) do result=result | integer(args[i]) end
    return result & mask
end
function bits.bxor(...)
    local args, result={...}, 0
    for i=1,select("#",...) do result=result ~ integer(args[i]) end
    return result & mask
end
function bits.bnot(x) return ~integer(x) & mask end

-- Interpret negative distances in the opposite direction. Check the range
-- first so even the minimum signed integer is never negated.
local function shift(x,n,left)
    if n<=-32 or n>=32 then return 0 end
    if n<0 then
        left=not left
        n=-n
    end
    if left then return (x << n) & mask end
    return x >> n
end
function bits.lshift(x,n) return shift(integer(x) & mask,integer(n),true) end
function bits.rshift(x,n) return shift(integer(x) & mask,integer(n),false) end
function bits.arshift(x,n)
    x,n=integer(x) & mask,integer(n)
    if x<sign or n<=0 then return shift(x,n,false) end
    if n>=32 then return mask end
    return (x >> n) | ((mask << (32-n)) & mask)
end

local function rotate(x,n)
    return ((x << n) | (x >> (32-n))) & mask
end
function bits.lrotate(x,n) return rotate(integer(x) & mask,integer(n) & 31) end
function bits.rrotate(x,n) return rotate(integer(x) & mask,32-(integer(n) & 31)) end

local function field(start,width)
    start=integer(start)
    if width==nil then width=1 else width=integer(width) end
    assert(start>=0,"field cannot be negative")
    assert(width>0,"width must be positive")
    assert(width<=32 and start<=32-width,"trying to access non-existent bits")
    return start,mask >> (32-width)
end
function bits.extract(x,start,width)
    x=integer(x)
    local pos,m=field(start,width)
    return (x >> pos) & m
end
function bits.replace(x,value,start,width)
    x,value=integer(x),integer(value)
    local pos,m=field(start,width)
    return (x & (mask ~ (m << pos))) | ((value & m) << pos)
end

bit32=bits
package.loaded.bit32=bits
