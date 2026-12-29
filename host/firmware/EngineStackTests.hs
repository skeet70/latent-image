{-# LANGUAGE OverloadedStrings #-}
module Main (main) where

import qualified ArmElf as ELF
import Control.Monad (unless)
import Data.Aeson (Value (Null), eitherDecodeStrict', object, (.=))
import Data.Aeson.Types (parseEither)
import Data.Bits (shiftR, (.&.), (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import Data.Either (isLeft)
import Data.List (mapAccumL)
import Data.Word (Word32)
import CallbackStacks (callbackDepths, fits, parseCallbackStacks)
import EngineStack
import qualified StackWalk as W
import System.Exit (exitFailure)

w32 :: Word32 -> B.ByteString
w32 value = B.pack [fromIntegral (value `shiftR` shift) | shift <- [0, 8, 16, 24]]

w16 :: Word32 -> B.ByteString
w16 = B.take 2 . w32

-- | One executable `.text` at `textBase` holding `code`, with global function symbols.
textElf :: Word32 -> [Word32] -> [(String, Word32, Word32)] -> B.ByteString
textElf textBase code functions = B.concat [header, padTo 0x100 header, text, names, strings, symtab, sectionHeaders]
 where
  text = B.concat (map w32 code)
  names = C.pack "\0.text\0.shstrtab\0.strtab\0.symtab\0"
  strings = B.singleton 0 <> C.pack (concatMap (\(name, _, _) -> name ++ "\0") functions)
  offsets = snd (mapAccumL (\offset (name, _, _) -> (offset + length name + 1, offset)) 1 functions)
  symtab = B.replicate 16 0 <> B.concat [w32 (fromIntegral offset) <> w32 address <> w32 size <> B.pack [0x12, 0] <> w16 1 | (offset, (_, address, size)) <- zip offsets functions]
  textAt = 0x100
  namesAt = textAt + B.length text
  stringsAt = namesAt + B.length names
  symtabAt = stringsAt + B.length strings
  headersAt = symtabAt + B.length symtab
  section name kind flags address offset size link entsize = B.concat (map w32 [name, kind, flags, address, fromIntegral offset, fromIntegral size, link, 0, 4, entsize])
  sectionHeaders = B.concat
    [ B.replicate 40 0
    , section 1 1 6 textBase textAt (B.length text) 0 0
    , section 7 3 0 0 namesAt (B.length names) 0 0
    , section 17 3 0 0 stringsAt (B.length strings) 0 0
    , section 25 2 0 0 symtabAt (B.length symtab) 3 16 ]
  header = B.pack [0x7f, 69, 76, 70, 1, 1, 1] <> B.replicate 9 0 <> w16 2 <> w16 40 <> w32 1 <> w32 textBase <> w32 0
    <> w32 (fromIntegral headersAt) <> w32 0 <> w16 52 <> w16 32 <> w16 0 <> w16 40 <> w16 5 <> w16 2
  padTo size bytes = B.replicate (size - B.length bytes) 0

bl :: Word32 -> Word32 -> Word32
bl from to = 0xeb000000 .|. (((to - (from + 8)) `shiftR` 2) .&. 0x00ffffff)

base :: Word32
base = 0x00c40000

inRuntime :: Word32 -> Bool
inRuntime address = base <= address && address < base + 0x1000

depthOf :: [Word32] -> [(String, Word32, Word32)] -> String -> Either StackRefusal Word32
depthOf code functions root = do
  let elf = either error id (ELF.parseElf (textElf base code functions))
  stackDepth elf inRuntime root

pathOf :: [Word32] -> [(String, Word32, Word32)] -> String -> Either StackRefusal StackPath
pathOf code functions root = do
  elf <- either error pure (ELF.parseElf (textElf base code functions))
  stackPath elf inRuntime root

-- | An image whose `rb_menu_engine_apply` and `rb_modal_entry` make the given reservations, whose
-- `rb_menu_engine_entry` runs `wrapper` and then `mov sp, r12`, and whose engine stack is `stack`
-- bytes above a `band`-byte guard band.
engineImage :: [Word32] -> [Word32] -> [Word32] -> Word32 -> Word32 -> ELF.Elf
engineImage engine modal wrapper stack band = either error id (ELF.parseElf (textElf base
  (map reserve engine ++ [0xe12fff1e] ++ map reserve modal ++ [0xe12fff1e] ++ wrapper ++ [0xe1a0d00c, 0xe12fff1e])
  [ ("rb_menu_engine_apply", base, 4 * engineWords)
  , ("rb_modal_entry", base + 4 * engineWords, 4 * (fromIntegral (length modal) + 1))
  , ("rb_menu_engine_entry", wrapperAt, 4 * (fromIntegral (length wrapper) + 2))
  , ("__rb_menu_engine_stack_bottom", base + 0x100, 0), ("__rb_menu_engine_stack_limit", base + 0x100 + band, 0)
  , ("__rb_menu_engine_stack_top", base + 0x100 + band + stack, 0) ]))
 where
  -- `sub sp, sp, #bytes` for a multiple of 4 below 1024.
  reserve bytes = 0xe24ddf00 .|. (bytes `shiftR` 2)
  engineWords = fromIntegral (length engine) + 1
  wrapperAt = base + 4 * (engineWords + fromIntegral (length modal) + 1)

engineBound :: [Word32] -> [Word32] -> [Word32] -> Word32 -> Word32 -> Either String (Word32, Word32, Word32)
engineBound engine modal wrapper stack band =
  (\report -> (reportEngine report, reportEngineStack report, reportWrapper report))
    <$> checkEngineStack taskOneBudget (engineImage engine modal wrapper stack band) inRuntime

main :: IO ()
main = do
  let push4lr = 0xe92d4010; pop4pc = 0xe8bd8010; sub16 = 0xe24dd010; add16 = 0xe28dd010
      push47lr = 0xe92d40f0; pop47pc = 0xe8bd80f0
      -- root: push {r4, lr}; sub sp, #16; bl callee; add sp, #16; pop {r4, pc}
      root = [push4lr, sub16, bl (base + 8) (base + 20), add16, pop4pc]
      -- callee: push {r4-r7, lr}; bl stock; pop {r4-r7, pc}
      callee = [push47lr, bl (base + 24) 0x00d52684, pop47pc]
      functions = [("root", base, 20), ("callee", base + 20, 12)]
      table = [0xe3500001,0x8a000007,0xe28f1000,0xe791f100,base+24,base+32,sub16,0xe12fff1e,0xe24dd008,0xe12fff1e,0xe12fff1e]
      tableSymbols = [("table",base,44),("$d",base+16,0),("$a",base+24,0)]
      indirect = either error id (ELF.parseElf (textElf base
        [push4lr, 0xe12fff30, pop4pc, 0xe12fff11, sub16, 0xe12fff1e]
        [("root", base, 12), ("callback", base + 12, 4), ("leaf", base + 16, 8)]))
      rootRow = ("root", 4, "fixture register binding", [OwnedTarget "callback"])
      callbackRow targets = ("callback", 0, "fixture tail binding", targets)
      declare = either error id . stackTable 64
      exact :: [Value] -> [Value] -> StackTable
      exact rows bounds = either error id (parseEither parseStackTable (object
        ["schema" .= (1 :: Int), "retained_reserve" .= Null, "sites" .= rows, "retained_bounds" .= bounds]))
      exactBound target bytes = object
        ["target" .= (target :: Word32), "bytes" .= (bytes :: Word32), "evidence" .= ("fixture leaf" :: String)]
      exactRow symbol offset target = object
        ["symbol" .= (symbol :: String), "offset" .= (offset :: Word32), "evidence" .= ("fixture target" :: String)
        , "targets" .= [target]]
      targetAddress = 0x00d52684
      directImage = load base (root ++ callee) functions
      explicitLeaf table' = pathBytes <$> stackPathWithTable directImage inRuntime table' "root"
      explicitIndirect bounds = pathBytes <$> stackPathWithTable indirect inRuntime
        (exact [exactRow "root" 4 (object ["owned" .= ("callback" :: String)]),
                exactRow "callback" 0 (object ["retained" .= targetAddress])] bounds) "root"
      indirectPath rows = stackPathWithTable indirect inRuntime (declare rows) "root"
      inventory tableInput = fmap (map (\site -> (transferSymbol site, transferOffset site, transferLinks site)))
        (stackInventory indirect inRuntime tableInput "root")
      missingCallback = case indirectPath [rootRow] of
        Left (UndeclaredTransfer site) -> transferSymbol site == "callback" && transferOffset site == 0
        _ -> False
      remote = base + 0x10000
      linkedImages =
        [ StackImage (load base [push4lr, bl (base + 4) (base + 12), pop4pc, bl (base + 12) remote - 0x01000000]
            [("loader_root", base, 12)]) (\address -> base <= address && address < base + 12)
        , StackImage (load remote [sub16, bl (remote + 4) 0x00d52684, add16, 0xe12fff1e] [("bank_target", remote, 16)])
            (\address -> remote <= address && address < remote + 16)
        ]
      veneered =
        [ StackImage (load base [push4lr, 0xe12fff30, pop4pc, bl (base + 12) remote - 0x01000000] [("root", base, 12)])
            (\address -> base <= address && address < base + 12)
        , StackImage (load remote [sub16, add16, 0xe12fff1e] [("bank_target", remote, 12)])
            (\address -> remote <= address && address < remote + 12)
        ]
      load at words_ symbols = either error id (ELF.parseElf (textElf at words_ symbols))
      pivot = load base
        [push4lr, bl (base + 4) (base + 12), pop4pc
        , 0xe3500000, 0x0a000001, 0xe590d000, 0xe12fff11, sub16, 0xe12fff1e]
        [("root", base, 12), ("pivot", base + 12, 24)]
      switchTable word = either error id (eitherDecodeStrict' (C.pack
        ("{\"schema\":1,\"retained_reserve\":0,\"sites\":[],\"switches\":[{\"symbol\":\"pivot\",\"offset\":8,\"word\":"
        ++ show (word :: Word32) ++ ",\"evidence\":\"fixture leaves the current stack\"}]}")) >>= parseEither parseStackTable)
      -- Halfwords in memory order; an odd count is padded with `nop`.
      halves (low : high : rest) = (low .|. high * 0x10000) : halves rest
      halves [low] = [low .|. 0xbf000000]
      halves [] = []
      thumbImage code functions' = load base (halves code) (functions' ++ [("$t", base, 0)])
      thumbDepth code size = stackDepth (thumbImage code [("root", base + 1, size)]) inRuntime "root"
      -- push {r4, lr}; sub sp, #16; bl callee; add sp, #16; pop {r4, pc} | callee: push {r4-r7, lr}; pop {r4-r7, pc}
      thumbCalls = [0xb510, 0xb084, 0xf000, 0xf802, 0xb004, 0xbd10, 0xb5f0, 0xbdf0]
      thumbFunctions = [("root", base + 1, 12), ("callee", base + 13, 4)]
      -- A callback `cb_root` and its callee, 44 bytes deep, on a stack that leaves `room`.
      callbackStacks = callbacksOn 0 (thumbImage thumbCalls [("cb_root", base + 1, 12), ("module6callee", base + 13, 4)])
      callbacksOn (core :: Int) image declared stack room = do
        declaration <- parseEither parseCallbackStacks (object
          [ "schema" .= (1 :: Int), "exported_prefix" .= ("cb_" :: String)
          , "stacks" .= [object ["name" .= ("peer" :: String), "bytes" .= (100 + room :: Word32), "reserve" .= (100 :: Word32), "core" .= core, "evidence" .= ("fixture" :: String)]]
          , "callbacks" .= [object [key .= (name :: String), "stacks" .= [stack :: String]] | (key, name) <- declared] ])
        map fits <$> callbackDepths image inRuntime declaration
      cases =
        [ ("a frame adds its pushes, its reservation and its deepest callee", depthOf (root ++ callee) functions "root" == Right 44)
        , ("the path reports the deeper sibling rather than summing sibling frames",
            pathOf [push4lr, bl (base + 4) (base + 16), bl (base + 8) (base + 24), pop4pc, sub16, 0xe12fff1e, push47lr, pop47pc]
              [("root", base, 16), ("first", base + 16, 8), ("second", base + 24, 8)] "root"
              == Right (StackPath 28 [StackFrame "root" base 8, StackFrame "second" (base + 24) 20]))
        , ("a stock callee adds nothing", depthOf (root ++ callee) functions "callee" == Right 20)
        , ("recursion reports its reason and entry", depthOf [push4lr, bl base base, pop4pc] [("loop", base, 12)] "loop" == Left (Recursion base))
        , ("a variable reservation reports its reason and site", depthOf [push4lr, 0xe04dd000, pop4pc] [("alloca", base, 12)] "alloca" == Left (InstructionRefused (base + 4) W.VariableReservation))
        , ("vpush reserves its double registers", depthOf [0xed2d8b04, 0xecbd8b04, 0xe12fff1e] [("root", base, 12)] "root" == Right 16)
        , ("vpush reserves its single registers", depthOf [0xed2d8a02, 0xecbd8a02, 0xe12fff1e] [("root", base, 12)] "root" == Right 8)
        , ("VFP loads, stores and arithmetic on the frame are neutral",
            depthOf [push4lr, 0xed8d8b02, 0xed9d8b02, 0xee300a20, pop4pc] [("root", base, 20)] "root" == Right 8)
        , ("a VFP compare and flag transfer are neutral", depthOf [0xeeb50a40, 0xeef1fa10, 0xe12fff1e] [("root", base, 12)] "root" == Right 0)
        , ("vstmia sp! refuses", depthOf [0xecad8b02, 0xe12fff1e] [("root", base, 8)] "root" == Left (InstructionRefused base W.UnaccountedSpWrite))
        , ("vldmdb sp! refuses", depthOf [0xed3d8b02, 0xe12fff1e] [("root", base, 8)] "root" == Left (InstructionRefused base W.UnaccountedSpWrite))
        , ("a VFP move into sp refuses", depthOf [0xee10da10, 0xe12fff1e] [("root", base, 8)] "root" == Left (InstructionRefused base W.UnaccountedSpWrite))
        , ("a doubleword VFP move into sp refuses", depthOf [0xec5d0b10, 0xe12fff1e] [("root", base, 8)] "root" == Left (InstructionRefused base W.UnaccountedSpWrite))
        , ("an odd-count doubleword vpush refuses", depthOf [0xed2d8b03, 0xe12fff1e] [("root", base, 8)] "root" == Left (InstructionRefused base W.FloatingPoint))
        , ("an SP realignment around a call reserves its slack",
            depthOf ([push4lr, 0xe1a0400d, 0xe3cdd007, bl (base + 12) (base + 24), 0xe1a0d004, pop4pc] ++ callee) [("veneer", base, 24), ("callee", base + 24, 12)] "veneer" == Right 32)
        , ("an SP restore from a register written otherwise refuses",
            depthOf [push4lr, 0xe1a0400d, 0xe2844004, 0xe1a0d004, pop4pc] [("moved", base, 20)] "moved" == Left (InstructionRefused (base + 12) W.UnaccountedSpWrite))
        , ("an SP mask that is not a power-of-two realignment refuses",
            depthOf [push4lr, 0xe3cdd006, pop4pc] [("masked", base, 12)] "masked" == Left (InstructionRefused (base + 4) W.UnaccountedSpWrite))
        , ("indirect owned callees are outside the reported direct depth", depthOf [push4lr, 0xe12fff30, pop4pc, sub16, 0xe12fff1e] [("root", base, 12), ("callback", base + 12, 8)] "root" == Right 8)
        , ("an undeclared transfer in an indirect owned callee refuses", missingCallback)
        , ("a declared owned tail target adds its frame", (pathBytes <$> indirectPath [rootRow, callbackRow [OwnedTarget "leaf"]]) == Right 24)
        , ("a retained alternative adds one reserve to the calling path",
            (pathBytes <$> indirectPath [rootRow, callbackRow [OwnedTarget "leaf", RetainedTarget 0x100]]) == Right 72)
        , ("table mode charges retained direct calls without adding sibling frames",
            (pathBytes <$> stackPathWithTable (either error id (ELF.parseElf (textElf base (root ++ callee) functions)))
              inRuntime (declare []) "root") == Right 108)
        , ("exact mode refuses a retained direct call without its bound", explicitLeaf (exact [] []) == Left (UnboundedRetainedCall targetAddress))
        , ("exact mode refuses a retained indirect target without its bound", explicitIndirect [] == Left (UnboundedRetainedCall targetAddress))
        , ("exact mode charges the bound of the actual retained target",
            explicitLeaf (exact [] [exactBound targetAddress 32]) == Right 76
            && explicitIndirect [exactBound targetAddress 32] == Right 40)
        , ("a zero bound is usable only when declared for the reached target",
            explicitLeaf (exact [] [exactBound targetAddress 0]) == Right 44
            && explicitLeaf (exact [] [exactBound (targetAddress + 4) 0]) == Left (UnboundedRetainedCall targetAddress))
        , ("inventory discovers nested transfers through a partial table",
            inventory Nothing == Right [("root", 4, True)] &&
              inventory (Just (declare [rootRow])) == Right [("root",4,True), ("callback",0,False)])
        , ("an explicitly unreachable transfer does not behave like a missing row",
            (pathBytes <$> indirectPath [rootRow, callbackRow []]) == Right 8)
        , ("a direct veneer into a second ELF charges the remote frame, and reports the retained edge",
            stackLinkedPaths linkedImages (declare []) [StackEntryAddress base] == [Right (StackPath 88
              [StackFrame "loader_root" base 8, StackFrame "bank_target" remote 16, StackFrame "<retained reserve>" 0x00d52684 64])]
              && stackLinkedInventory linkedImages Nothing [StackEntryAddress base] == [Right (StackInventory [] [DirectSite (remote + 4) 0x00d52684] [])])
        , ("a retained target published as a veneer into a second ELF charges the owned frame",
            stackLinkedPaths veneered (declare [("root", 4, "fixture veneer binding", [RetainedTarget (base + 12)])]) [StackEntryAddress base]
              == [Right (StackPath 24 [StackFrame "root" base 8, StackFrame "bank_target" remote 16])])
        , ("a retained target inside the runtime refuses",
            stackLinkedPaths veneered (declare [("root", 4, "fixture runtime binding", [RetainedTarget remote])]) [StackEntryAddress base]
              == [Left (InvalidRetainedTarget remote)])
        , ("a stack switch drops downstream transfers but keeps the branch still on the current stack",
            (pathBytes <$> stackPathWithTable pivot inRuntime (switchTable 0xe590d000) "root") == Right 24)
        , ("a changed stack-switch instruction refuses instead of silently removing its path",
            stackPathWithTable pivot inRuntime (switchTable 0xe590d004) "root" == Left (InvalidStackSwitch "pivot" 8))
        , ("a restore of sp from r11 is accepted", depthOf [push4lr, sub16, 0xe1a0d00b, pop4pc] [("restore", base, 16)] "restore" == Right 24)
        , ("a register move into sp refuses", isLeft (depthOf [push4lr, 0xe1a0d000, pop4pc] [("moved", base, 12)] "moved"))
        , ("a load into sp refuses", isLeft (depthOf [push4lr, 0xe590d000, pop4pc] [("loaded", base, 12)] "loaded"))
        , ("an interior direct target accounts for its enclosing frame",
            depthOf ([push4lr, sub16, bl (base + 8) (base + 24), add16, pop4pc] ++ callee) functions "root" == Right 44)
        , ("a missing root refuses", isLeft (depthOf (root ++ callee) functions "absent"))
        , ("a bounded mapped branch table accounts for every arm", depthOf table tableSymbols "table" == Right 24)
        , ("a Thumb frame adds its pushes, its reservation and its deepest callee",
            stackDepth (thumbImage thumbCalls thumbFunctions) inRuntime "root" == Right 44)
        , ("an ARM caller's blx reaches a Thumb callee's frame",
            stackDepth (load base ([push4lr, 0xfa000000, pop4pc] ++ halves [0xb5f0, 0xbdf0])
              [("root", base, 12), ("callee", base + 13, 4), ("$a", base, 0), ("$t", base + 12, 0)]) inRuntime "root" == Right 28)
        , ("a wide Thumb reservation is decoded", thumbDepth [0xb510, 0xf5ad, 0x7d00, 0xf50d, 0x7d00, 0xbd10] 12 == Right 520)
        , ("a conditional return in an IT block does not end the frame", thumbDepth [0xb580, 0xbf08, 0xbd80, 0xb082, 0xb002, 0xbd80] 12 == Right 16)
        , ("a Thumb register call is in the inventory",
            (map (\site -> (transferSymbol site, transferOffset site, transferLinks site))
              <$> stackInventory (thumbImage [0xb510, 0x4798, 0xbd10] [("root", base + 1, 6)]) inRuntime Nothing "root") == Right [("root", 2, True)])
        , ("a callback is held to the room its stack leaves",
            callbackStacks [("symbol", "cb_root"), ("path", "6callee")] "peer" 44 == Right [True, True]
              && callbackStacks [("symbol", "cb_root")] "peer" 43 == Right [False])
        , ("an exported callback with no declared stack refuses", isLeft (callbackStacks [("path", "6callee")] "peer" 44))
        , ("a declared callback the link lacks refuses", isLeft (callbackStacks [("symbol", "cb_root"), ("symbol", "cb_absent")] "peer" 44))
        , ("on core 1 a callback may reach ARM code only, and no register branch",
            callbacksOn 1 (load base (root ++ callee) [("cb_root", base, 20), ("callee", base + 20, 12)]) [("symbol", "cb_root")] "peer" 100 == Right [True]
              && isLeft (callbacksOn 1 (thumbImage thumbCalls [("cb_root", base + 1, 12), ("module6callee", base + 13, 4)]) [("symbol", "cb_root")] "peer" 100)
              && isLeft (callbacksOn 1 (load base [push4lr, 0xe12fff30, pop4pc] [("cb_root", base, 12)]) [("symbol", "cb_root")] "peer" 100))
        , ("a callback on an undeclared stack refuses", isLeft (callbackStacks [("symbol", "cb_root")] "other" 44))
        , ("a linker thunk charges its target and is no register transfer",
            let -- root: push {r4, lr}; b.w thunk | thunk: movw r12, #17; movt r12, #0xc4; bx r12 | callee: push {r4-r7, lr}; pop {r4-r7, pc}
                image = thumbImage [0xb510, 0xf000, 0xb800, 0xf240, 0x0c11, 0xf2c0, 0x0cc4, 0x4760, 0xb5f0, 0xbdf0]
                  [("root", base + 1, 6), ("__Thumbv7ABSLongThunk_callee", base + 7, 10), ("callee", base + 17, 4)]
            in stackDepth image inRuntime "root" == Right 28 && stackInventory image inRuntime Nothing "root" == Right [])
        , ("an undecodable Thumb word refuses the bound and the inventory",
            let image = thumbImage [0xb510, 0xfa00, 0x0000, 0xbd10] [("root", base + 1, 8)]
                refusal = InstructionRefused (base + 2) W.UnadmittedEncoding
            in stackDepth image inRuntime "root" == Left refusal && stackInventory image inRuntime Nothing "root" == Left refusal)
        , ("a floating-point instruction in Thumb refuses", thumbDepth [0xb510, 0xee30, 0x0a20, 0xbd10] 8 == Left (InstructionRefused (base + 2) W.FloatingPoint))
        , ("a register move into sp in Thumb refuses", thumbDepth [0xb510, 0x46a5, 0xbd10] 6 == Left (InstructionRefused (base + 2) W.UnaccountedSpWrite))
        , ("a Thumb function no mapping symbol marks refuses",
            stackInventory (load base (halves thumbCalls) thumbFunctions) inRuntime Nothing "root" == Left (InstructionSetMismatch base))
        , ("an ARM symbol over Thumb code refuses",
            stackInventory (thumbImage thumbCalls [("root", base, 12), ("callee", base + 13, 4)]) inRuntime Nothing "root" == Left (InstructionSetMismatch base))
        , ("the engine and the stock margin fit the engine stack", engineBound [512] [136] [] (512 + 1024) 512 == Right (512, 512 + 1024, 0))
        , ("the engine and the stock margin one byte past the engine stack refuse", isLeft (engineBound [512] [136] [] (512 + 1023) 512))
        , ("the engine is not charged to task 1's headroom", engineBound [1020, 1020] [136] [] 4096 2040 == Right (2040, 4096, 0))
        , ("the modal dispatcher past task 1's headroom refuses", isLeft (engineBound [8] [1020, 1020] [] 4096 1024))
        , ("a guard band smaller than an engine frame refuses", isLeft (engineBound [512] [136] [] 4096 508))
        , ("the wrapper's frame before its switch is charged to task 1 with the modal dispatcher",
            engineBound [8] [1020, 628] [push4lr] 4096 512 == Right (8, 4096, 8))
        , ("the wrapper's frame past task 1's headroom refuses", isLeft (engineBound [8] [1020, 628] [push4lr, push4lr] 4096 512))
        , ("a wrapper that calls before switching stacks refuses", isLeft (engineBound [8] [136] [bl base base] 4096 512))
        , ("an image without the engine stack refuses",
            isLeft (checkEngineStack taskOneBudget (either error id (ELF.parseElf (textElf base [0xe12fff1e, 0xe12fff1e]
              [("rb_menu_engine_apply", base, 4), ("rb_modal_entry", base + 4, 4)]))) inRuntime))
        ]
      failures = [label | (label, passed) <- cases, not passed]
  mapM_ (putStrLn . ("FAIL: " ++)) failures
  unless (null failures) exitFailure
  putStrLn ("engine stack tests passed: " ++ show (length cases))
