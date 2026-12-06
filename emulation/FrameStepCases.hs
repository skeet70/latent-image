{-# LANGUAGE GHC2021 #-}
{-# LANGUAGE OverloadedStrings #-}
-- | Native differential of the VGLIB frame step `0x6d7920` (image 4) and the owned `rb_render_frame_entry`
-- (replacement/render_adapter/frame.rs, frame.S). Both run the same classes with every callee scripted; the expected
-- events and memory come from the stock body's bytes (reports/display-render-contracts/vglib-frame.md). The stock runs'
-- executed and condition bitmaps over `[0x6d7920,0x6d7e00)` must cover every word and both outcomes of every
-- conditional word.
module FrameStepCases (main) where

import Control.Monad (forM, forM_, unless)
import Data.Aeson (Value, object, (.=))
import qualified Data.Aeson.Key as K
import Data.Bits (shiftR, testBit, (.&.))
import qualified Data.ByteString as B
import Data.List (foldl', nub)
import Data.Word (Word8, Word32)
import GHC.Float (castWord32ToFloat)
import Emulation.Coverage (ExtentObservation (..), Observation (..), parseObservation)
import Emulation.NativeCase (runCase)
import Emulation.RenderCases
import qualified Emulation.Sha256 as Sha
import FujiAF.Host (ensure, get, list, str)
import FujiAF.JSON (encodeCanonical)
import Numeric (readHex)
import System.Directory (createDirectoryIfMissing, makeAbsolute)
import System.Environment (getArgs)
import System.FilePath ((</>))

newtype Mode = Mode Word32 deriving (Eq, Show)
-- | The ensure (`0x6d70a8(stage,1)`) or select (`0x6d788c`) call of a frame that returns nonzero.
data Failing = FirstCall | SecondCall deriving (Eq, Show)
-- | Whether `0x858e60(0x1103)` already reads `0x1202` on the owned publisher frame.
data Quality = QualitySet | QualityUnset deriving (Eq, Show)
-- | An empty VGLIB scene in the regions, with a 720x480 stage 0 whose buffers are the `G` words: the owned publisher's
-- frame. Without it stage 0 is 640x360 and the owned step renders the stock sequence.
data Scene = NoScene | EmptyScene Quality deriving (Eq, Show)
data Scenario = Scenario
  { name :: String, requested :: Mode, current :: Mode, front :: Word8, ensureFailure :: Maybe Failing
  , selectFailure :: Maybe Failing, callbacks :: [Word32], waitResult :: Word32, releaseResult :: Word32, scene :: Scene
  , floorWord :: Word32 }
data Role = Stock | Owned Candidate
data Candidate = Candidate { code :: B.ByteString, state :: B.ByteString, stateBase :: Word32, spans :: [(Word32, Word32)], bridge :: Word32 }
data Step = Event ServiceCall | Store Word32 B.ByteString

digest :: B.ByteString -> String
digest = Sha.sha256Hex . Sha.sha256

put :: Int -> B.ByteString -> B.ByteString -> B.ByteString
put offset bytes old = B.take offset old <> bytes <> B.drop (offset + B.length bytes) old

renderState, stateRegion, geometry, objectBase, stackBase, stackTop, exitAddress, callbackBase, osdRegister :: Word32
renderState = 0x008e2098
stateRegion = renderState - 4
geometry = 0x00828d9c
objectBase = 0x02100000
stackBase = 0x02000000
stackTop = 0x02004000
exitAddress = 0x02f80000
callbackBase = 0x02f00000
osdRegister = 0xfff6e0b4

stateBytes :: Int
stateBytes = 0x174

lockA, unlockA, optionA, manageA, selectA, renderA, handOffA, queueA, waitA :: Word32
lockA = 0x6d9478
unlockA = 0x6d9494
optionA = 0x6499d0
manageA = 0x6d70a8
selectA = 0x6d788c
renderA = 0x6d724c
handOffA = 0x6d76ec
queueA = 0x6cfc68
waitA = 0x7243a8

makeCurrentA, getIntegerA, setIntegerA, setVectorA, clearA, finishA, copyBuffersA, enterA, exitA :: Word32
makeCurrentA = 0x88bf94
getIntegerA = 0x858e60
setIntegerA = 0x858c04
setVectorA = 0x858c90
clearA = 0x85a1b0
finishA = 0x8586d8
copyBuffersA = 0x88d620
enterA = 0x7235d8
exitA = 0x7236b0

refused, noStage, latchToken :: Word32
refused = 0xffffff01
noStage = 0xffffffff
latchToken = 0x5a5a0001

surface, objectAt, display :: Word32 -> Word32 -> Word32
surface s b = 0x50000000 + 0x100 * (2 * s + b)
objectAt s b = objectBase + 0x40 * (2 * s + b)
display s b = 0x04100000 + 0x200000 * (2 * s + b)
specialSurface, specialObject, specialDisplay :: Word32
specialSurface = 0x50000f00
specialObject = objectBase + 0x40 * 12
specialDisplay = 0x06000000

callbackStub :: Word32 -> Word32
callbackStub slot = callbackBase + 0x40 * slot

-- | `render_stage_index` (`I4:6d7048-6d7098`).
stageIndex :: Word32 -> Word32
stageIndex mode = case mode of 2 -> 1; 3 -> 2; 5 -> 3; 6 -> 4; 7 -> 5; _ -> 0

-- | `render_next_buffer` (`I4:6d701c-6d7030`).
nextBuffer :: Word8 -> Word32
nextBuffer f = if f == 0 then 1 else 0

advanced :: Word8 -> Word8
advanced f = let x = f + 1 in if x > 1 then 0 else x

size :: Scenario -> Word32 -> (Word32, Word32)
size s 0 = case scene s of NoScene -> (640, 360); EmptyScene _ -> (720, 480)
size _ st = (100 + 16 * st, 60 + 8 * st)

renderResult :: Scenario -> Int -> Word32
renderResult s n = case scene s of NoScene -> 0x1a0 + 0x37 * fromIntegral n; EmptyScene _ -> floorResult s

-- | The render result `0x6d724c` leaves for a frame that draws nothing: 1 when the f32 at `R+0x154` exceeds zero.
floorResult :: Scenario -> Word32
floorResult s = if castWord32ToFloat (floorWord s) > 0 then 1 else 0

ev :: Word32 -> [Word32] -> Word32 -> Step
ev target args result = Event (call (ServiceAddress target) args result)

(|>) :: Step -> Either [Step] [Step] -> Either [Step] [Step]
x |> Left xs = Left (x : xs)
x |> Right xs = Right (x : xs)
infixr 5 |>

-- | A call whose nonzero return ends the body at the `-255` exit.
gate :: Word32 -> [Word32] -> Bool -> Either [Step] [Step] -> Either [Step] [Step]
gate target args failed rest = ev target args (if failed then refused else 0) |> if failed then Left [] else rest

render :: Word32 -> Word32 -> Word32 -> Word32 -> Word32 -> Word32 -> Step
render pass width height surf obj result =
  Event ((call (ServiceAddress renderA) [pass, width, height, surf] result) {serviceReads = [MemoryArgument (Argument 13) 0 (wordsLE [obj])]})

handOff :: Word32 -> Word32 -> Word32 -> Word32 -> Step
handOff geom address mode result = ev handOffA [geom, address, mode, result .&. 0xff] 0

field :: Word32 -> Word32 -> Step
field offset value = Store (renderState + offset) (wordsLE [value])

-- | The stock body after the option request up to the registration (`I4:6d7948-6d7d90`); `Left` ends at the `-255`
-- exit.
stockBody :: Scenario -> Either [Step] [Step]
stockBody s
  | r == c = released noStage (stageIndex r)
  | r == 8 || r == 10 =
      gate manageA [0, 1] (ensureFailure s == Just FirstCall) $
        gate manageA [if r == 8 then 3 else 5, 1] (ensureFailure s == Just SecondCall) $
          field 0x80 r |> released noStage noStage
  | new == old = field 0x80 r |> released noStage new
  | otherwise = gate manageA [new, 1] (ensureFailure s == Just FirstCall) (field 0x80 r |> released old new)
  where
    Mode r = requested s
    Mode c = current s
    old = case c of 8 -> 3; 10 -> 5; _ -> stageIndex c
    new = stageIndex r
    b = nextBuffer (front s)
    (w0, h0) = size s 0
    selecting n surf = gate selectA [surf] (selectFailure s == Just n)
    released release stage = ev manageA [release, 0] (if release == noStage then 0xffffffe2 else releaseResult s) |> case r of
      8 -> let (w3, h3) = size s 3 in
        selecting FirstCall (surface 0 b) $ render 0 w0 h0 (surface 0 b) (objectAt 0 b) (renderResult s 1)
          |> selecting SecondCall (surface 3 b) (render 3 w3 h3 (surface 3 b) (objectAt 3 b) (renderResult s 2)
          |> handOff geometry (display 0 b) 1 (renderResult s 1) |> handOff (geometry + 0x30) (display 3 b) 0 (renderResult s 2) |> registration)
      10 ->
        selecting FirstCall (surface 0 b) $ render 0 w0 h0 (surface 0 b) (objectAt 0 b) (renderResult s 1)
          |> selecting SecondCall specialSurface (render 3 w0 h0 specialSurface specialObject (renderResult s 2)
          |> handOff geometry (display 0 b) 1 (renderResult s 1) |> handOff (geometry + 0x50) (display 5 b) 0 (renderResult s 2) |> registration)
      _ -> let (ws, hs) = size s stage in
        selecting FirstCall (surface stage b) $ render noStage ws hs (surface stage b) (objectAt stage b) (renderResult s 1)
          |> handOff (geometry + 16 * stage) (display stage b) 0 (renderResult s 1) |> registration
    registration = Right
      [ Store (renderState + 0x160) (B.singleton (advanced (front s))), ev optionA [0x30d, 0x16, optionRestore] 0
      , field 0x130 0x6d80f0, ev queueA [renderState + 0x130] 0 ]

optionRestore :: Word32
optionRestore = 0x42

-- | The owned publisher frame from the option request up to the registration: `render_stage` over the empty scene,
-- the hand-off as the submit transport, and the scanout bridge queued under the interrupt lock.
publisherBody :: Scenario -> Quality -> Word32 -> [Step]
publisherBody s quality bridgeAddress =
  [ (Event ((call (ServiceAddress makeCurrentA) [displayWord, surf, surf, contextWord] 1) {serviceReads = [IndirectMemoryArgument (Argument 13) 0 (wordsLE attributes)]}))
  , ev getIntegerA [0x1103] (if quality == QualitySet then 0x1202 else 0x1200) ] ++
  [ev setIntegerA [0x1103, 0x1202] 0 | quality == QualityUnset] ++
  [ ev setVectorA [0x1121, 4, renderState + 0x148] 0, ev clearA [0, 0, 720, 480] 0, field 0x15c 0, field 0x158 0
  , ev finishA [] 0, ev copyBuffersA [displayWord, surf, objectAt 0 b] 1 ] ++ [field 0x15c 1 | floorResult s == 1] ++
  [ handOff geometry (display 0 b) 0 (floorResult s)
  , Store (renderState + 0x160) (B.singleton (advanced (front s))), ev optionA [0x30d, 0x16, optionRestore] 0
  , field 0x130 bridgeAddress, ev enterA [] latchToken, ev queueA [renderState + 0x130] 0, ev exitA [latchToken] 0 ]
  where
    b = nextBuffer (front s)
    surf = surface 0 b
    attributes = [0x3fd8, 0x0021c000, 0x3fd9, 0x42c24000, 0x3fda, 0x42c24000, 0x3fdb, 0x42d32000, 0x3fdc, 0x42d32000, 0x3038]

displayWord, contextWord :: Word32
displayWord = 0xd15b0001
contextWord = 0xc0e70002

waitLocal :: Word32
waitLocal = stackTop - 36

-- | The whole step: lock, option, body, then the wait and the frame callbacks (`I4:6d7d94-6d7dfc`), or the unlock at
-- the `-255` exit. The owned role's publisher frame replaces the body and takes the latch under the lock after the
-- wait.
model :: Role -> Scenario -> ([Step], Word32, Bool)
model role s = case body of
  Left steps -> (start ++ steps ++ [ev unlockA [] 0], refused, False)
  Right steps -> (start ++ steps ++ [ev waitA [0xfefe, waitLocal, 100] (waitResult s)] ++ latch ++ concat [[field (0x118 + 4 * slot) 0, ev (callbackStub slot) [] 0] | slot <- callbacks s] ++ [field 0x4c 0, ev unlockA [] 0], 0, True)
  where
    start = [ev lockA [] 0, ev optionA [0x30d, 0x16, 9] 0]
    (body, latch) = case (role, scene s) of
      (Owned candidate, EmptyScene quality) -> (Right (publisherBody s quality (bridge candidate)), [ev enterA [] latchToken, ev exitA [latchToken] 0])
      _ -> (stockBody s, [])

events :: [Step] -> [ServiceCall]
events steps = [c | Event c <- steps]

initialState :: Scenario -> B.ByteString
initialState s = foldl' (\bytes (offset, value) -> put (offset + 4) value bytes) (B.replicate stateBytes 0) $
  [ (-4, wordsLE [optionRestore]), (0x4c, wordsLE [0x4c4c4c4c]), (0x50, wordsLE [0x50505050]), (0x7c, wordsLE [r]), (0x80, wordsLE [c])
  , (0x84, wordsLE [displayWord, contextWord]), (0xf0, wordsLE [specialSurface, specialObject]), (0x130, wordsLE [0x13013013])
  , (0x154, wordsLE [floorWord s, 0x15815815, 0x15c15c15]), (0x160, B.singleton (front s)) ] ++
  [(fromIntegral (0x90 + 8 * st + 4 * b), wordsLE [surface st b]) | st <- [0 .. 5], b <- [0, 1]] ++
  [(fromIntegral (0xc0 + 8 * st + 4 * b), wordsLE [objectAt st b]) | st <- [0 .. 5], b <- [0, 1]] ++
  [(fromIntegral (0x118 + 4 * slot), wordsLE [callbackStub slot]) | slot <- callbacks s]
  where
    Mode r = requested s
    Mode c = current s

finalState :: Scenario -> [Step] -> B.ByteString
finalState s steps = foldl' apply (initialState s) steps
  where
    apply bytes (Store address value) = put (fromIntegral (address - stateRegion)) value bytes
    apply bytes _ = bytes

geometryBytes :: Scenario -> B.ByteString
geometryBytes s = B.concat [halfLE [fromIntegral w, fromIntegral h] <> wordsLE [display st 0, display st 1, 0] | st <- [0 .. 5], let (w, h) = size s st]

objectBytes :: B.ByteString
objectBytes = B.concat [put 0x1c (wordsLE [address]) (B.replicate 0x40 0) | address <- [display st b | st <- [0 .. 5], b <- [0, 1]] ++ [specialDisplay]]

-- | Group sentinels `0x8fa2a4` linked to themselves, zero counts at `0x8fa3c4`, display mode `0x8fa5fc` and mirror
-- byte `0x8fa7e2` zero.
groupBytes :: B.ByteString
groupBytes = foldl' (\bytes g -> put (12 * g) (wordsLE [sentinel g, sentinel g, 0]) bytes) (B.replicate 0x540 0) [0 .. 23]
  where sentinel g = 0x8fa2a4 + 12 * fromIntegral g

-- | Fallback slot of `FrameRecord::fallbacks` the owned step counts for a stock-sequence frame.
fallbackReason :: Scenario -> Int
fallbackReason s
  | r /= c = 0
  | c == 8 || c == 10 = 1
  | stageIndex c /= 0 = 2
  | otherwise = 4
  where
    Mode r = requested s
    Mode c = current s

-- | The frame record (README.md, "Frame record") after the step.
record :: B.ByteString -> Scenario -> Bool -> B.ByteString
record initial s waited = case scene s of
  NoScene -> put 0x44 (wordsLE [if i == fallbackReason s then 1 else 0 | i <- [0 .. 11]]) common
  EmptyScene _ ->
    let back = fromIntegral (nextBuffer (front s))
     in put 0x08 (wordsLE [1, 0, 1, 0, 0, 0]) $ put (0x20 + 8 * back) (wordsLE [1, 0]) $ put (0x30 + 4 * back) (wordsLE [2]) $ put 0x38 (wordsLE [1, 1]) common
  where common = put 0x40 (wordsLE [if waited && waitResult s /= 0 then 1 else 0]) initial

emit :: FilePath -> B.ByteString -> Role -> Scenario -> IO FilePath
emit output image role s = do
  let (steps, result, waited) = model role s
      ident = name s ++ (case role of Stock -> "-stock"; Owned _ -> "-owned")
      slice address count = B.take count (B.drop (fromIntegral (address - 0x0061c400)) image)
      sceneRegions = case scene s of
        NoScene -> []
        EmptyScene _ -> [("node-pool", 0x008e22a4, "r", B.replicate 0x18000 0), ("groups", 0x008fa2a4, "r", groupBytes), ("osd-register", osdRegister, "r", wordsLE [0x04500000])]
      codeRegions = case role of
        Stock -> [("frame", 0x006d7920, "rx", slice 0x006d7920 0x4e0), ("helpers", 0x006d700c, "rx", slice 0x006d700c 0x9c)]
        Owned candidate -> [("candidate", 0x01800000, "rx", code candidate), ("candidate-state", stateBase candidate, "rw", state candidate)]
      regions =
        [ ("render-state", stateRegion, "rw", initialState s), ("geometry", geometry, "r", geometryBytes s), ("objects", objectBase, "r", objectBytes)
        , ("stack", stackBase, "rw", B.replicate (fromIntegral (stackTop - stackBase) + 0x1000) 0), ("exit", exitAddress, "rx", wordsLE [0xe12fff1e]) ]
          ++ sceneRegions ++ codeRegions
      functions = case role of
        Stock -> [(0x006d7920, 0x4e0), (0x006d700c, 0x34), (0x006d7040, 0x68)]
        Owned candidate -> spans candidate
      calls = events steps
      targets = map ServiceAddress (nub ([lockA, unlockA, optionA, manageA, selectA, renderA, handOffA, queueA, waitA] ++ map callbackStub [0 .. 5] ++
        [address | ServiceCall (ServiceAddress address) _ _ _ _ <- calls]))
      final = finalState s steps
      ownedState = case role of
        Stock -> []
        Owned candidate -> [object ["region" .= ("candidate-state" :: String), "offset" .= (0 :: Int), "hex" .= hexBytes (record (B.take 0x78 (state candidate)) s waited)]]
      ignoredState = case role of
        Stock -> []
        Owned candidate -> [object ["region" .= ("candidate-state" :: String), "offset" .= (0x78 :: Int), "length" .= (B.length (state candidate) - 0x78), "reason" .= ("caller-output" :: String)]]
      regs = [("r0", 0x10101010), ("r1", 0x11111111), ("r2", 0x22222222), ("r3", 0x33333333), ("r4", 0x44444444), ("r5", 0x55555555), ("r6", 0x66666666), ("r7", 0x77777777), ("r8", 0x88888888), ("r9", 0x99999999), ("r10", 0xaaaaaaaa), ("r11", 0xbbbbbbbb), ("r12", 0xcccccccc), ("sp", stackTop), ("lr", exitAddress), ("cpsr", 0x10)]
      registers values = object [K.fromString key .= addressText value | (key, value) <- values]
      entry = case role of Stock -> 0x006d7920; Owned _ -> 0x01800000
  artifacts <- forM regions $ \(region, _, _, bytes) -> do
    let filename = ident ++ "-" ++ region ++ ".bin"
    B.writeFile (output </> filename) bytes
    pure (object ["id" .= region, "path" .= filename, "size" .= B.length bytes, "sha256" .= digest bytes])
  let regionJSON (region, address, permissions, bytes) = object ["id" .= region, "address" .= addressText address, "size" .= B.length bytes, "permissions" .= (permissions :: String), "initial" .= object ["artifact" .= region, "offset" .= (0 :: Int), "length" .= B.length bytes]]
      document = object $
        [ "schema_version" .= (1 :: Int), "id" .= ident, "origin" .= ("stock" :: String)
        , "provenance" .= ("Expected events and memory from the image-4 bytes of 0x6d7920 and its helpers 0x6d700c/0x6d7040 (reports/display-render-contracts/vglib-frame.md); every other callee is scripted." :: String)
        , "cpu" .= object ["architecture" .= ("arm" :: String), "model" .= ("cortex-r5f" :: String), "mode" .= ("arm" :: String), "endian" .= ("little" :: String)]
        , "artifacts" .= artifacts, "entry" .= addressText entry, "exit" .= addressText exitAddress, "registers" .= registers regs
        , "regions" .= map regionJSON regions
        , "functions" .= [object ["address" .= addressText address, "size" .= count] | (address, count) <- functions]
        , "stubs" .= callsJSON targets calls, "limits" .= object ["instructions" .= (4000000 :: Int), "wall_ms" .= (10000 :: Int)]
        , "expected" .= object
            [ "status" .= ("returned" :: String)
            , "registers" .= registers (("pc", exitAddress) : ("r0", result) : filter (\(key, _) -> key `elem` ["r4", "r5", "r6", "r7", "r8", "r9", "r10", "r11", "sp"]) regs)
            , "ignored_memory" .= [object ["region" .= ("stack" :: String), "offset" .= (0 :: Int), "length" .= (stackTop - stackBase)]]
            , "memory" .= (object ["region" .= ("render-state" :: String), "offset" .= (0 :: Int), "hex" .= hexBytes final] : ownedState)
            , "events" .= eventsJSON calls ]
        , "exclusions" .= ([ "Every callee except render_stage_index and render_next_buffer is scripted; the OpenVG client, display queue and scheduler are not executed."
                           , "The owned link's statics after the frame record are excluded; the record is exact." ] :: [String]) ]
        ++ ["ignored_memory" .= ignoredState | not (null ignoredState)]
      path = output </> ident ++ ".json"
  B.writeFile path (encodeCanonical document)
  pure path

base :: Scenario
base = Scenario "" (Mode 0) (Mode 0) 0 Nothing Nothing [] 0 0 NoScene 0x3f800000

transition :: Word32 -> Word32 -> Scenario
transition from to = base {name = "transition-" ++ show from ++ "-to-" ++ show to, requested = Mode to, current = Mode from}

steady :: Word32 -> Scenario
steady m = base {name = "steady-" ++ show m, requested = Mode m, current = Mode m}

scenarios :: [Scenario]
scenarios =
  [steady m | m <- [0, 2, 3, 4, 5, 6, 7]] ++
  [ (steady 2) {name = "steady-2-front-1", front = 1}, (steady 2) {name = "steady-2-front-2", front = 2}
  , (steady 0) {name = "steady-0-front-1", front = 1} ] ++
  concat [ [transition from to, (transition from to) {name = name (transition from to) ++ "-ensure-first", ensureFailure = Just FirstCall}
           , (transition from to) {name = name (transition from to) ++ "-ensure-second", ensureFailure = Just SecondCall}]
         | (from, to) <- [(0, 8), (0, 10)] ] ++
  [transition 10 8, transition 8 10, (transition 2 8) {name = "transition-2-to-8-front-1", front = 1}] ++
  [ transition 0 1, transition 0 2, (transition 0 2) {name = "transition-0-to-2-ensure-first", ensureFailure = Just FirstCall}
  , transition 2 5, transition 8 2, transition 8 5, transition 10 2, transition 10 7, (transition 3 4) {releaseResult = 0xfffffff6} ] ++
  concat [ [steady m, (steady m) {name = "steady-" ++ show m ++ "-select-first", selectFailure = Just FirstCall}
           , (steady m) {name = "steady-" ++ show m ++ "-select-second", selectFailure = Just SecondCall}
           , (steady m) {name = "steady-" ++ show m ++ "-front-1", front = 1}]
         | m <- [8, 10] ] ++
  [ (steady 2) {name = "steady-2-select-first", selectFailure = Just FirstCall}
  , (steady 0) {name = "steady-0-select-first", selectFailure = Just FirstCall}
  , (steady 3) {name = "steady-3-callbacks-all", callbacks = [0 .. 5]}
  , (steady 3) {name = "steady-3-callbacks-sparse", callbacks = [1, 4]}
  , (steady 8) {name = "steady-8-callbacks", callbacks = [0]}
  , (steady 6) {name = "steady-6-wait-failed", waitResult = 0xfffffff0}
  , (steady 0) {name = "publisher-front-0", scene = EmptyScene QualitySet}
  , (steady 0) {name = "publisher-front-1", front = 1, scene = EmptyScene QualityUnset, callbacks = [0, 5], waitResult = 0xffffffff} ] ++
  [ (steady 0) {name = "publisher-floor-" ++ label, scene = EmptyScene QualitySet, floorWord = word}
  | (label, word) <- [("zero", 0), ("negative-zero", 0x80000000), ("denormal-height", 480), ("negative", 0xbf800000)
                     , ("nan", 0x7fc00000), ("infinity", 0x7f800000), ("negative-infinity", 0xff800000)] ]

loadCandidate :: FilePath -> FilePath -> IO Candidate
loadCandidate binary symbols = do
  bytes <- B.readFile binary
  listing <- lines <$> readFile symbols
  let rows = [(address, count, tag, symbol) | line <- listing, [a, z, tag, symbol] <- [words line], Just address <- [hex a], Just count <- [hex z]]
      named symbol = case [address | (address, _, _, n) <- rows, n == symbol] ++ [address | line <- listing, [a, _, n] <- [words line], n == symbol, Just address <- [hex a]] of
        [address] -> pure address
        _ -> fail ("candidate symbol " ++ symbol ++ " absent or repeated")
  entry <- named "rb_render_frame_entry"
  stateStart <- named "__frame_state_start"
  stateEnd <- named "__frame_state_end"
  recordAt <- named "rb_render_frame_record"
  bridgeAt <- named "rb_render_frame_scanout_bridge"
  ensure (entry == 0x01800000) "rb_render_frame_entry is not at 0x01800000"
  ensure (recordAt == stateStart) "the frame record does not open the candidate state"
  ensure (stateEnd == 0x01800000 + fromIntegral (B.length bytes) && stateStart < stateEnd) "candidate image and state bounds differ"
  let split = fromIntegral (stateStart - 0x01800000)
      functions = nub [(address, count) | (address, count, tag, _) <- rows, tag `elem` ["t", "T"], count > 0, address + count <= stateStart]
      initialRecord = B.take 0x78 (B.drop split bytes)
  ensure (initialRecord == B.pack (map (fromIntegral . fromEnum) ("RBFR" :: String)) <> wordsLE (1 : replicate 28 0)) "initial frame record differs from README.md layout"
  pure (Candidate (B.take split bytes) (B.drop split bytes) stateStart functions bridgeAt)
  where
    hex text = case readHex text of [(value, "")] -> Just value; _ -> Nothing

frameExtent :: (Word32, Int)
frameExtent = (0x006d7920, 0x4e0 `div` 4)

data Bits = Bits { executed :: [Bool], passed :: [Bool], failed :: [Bool] }

frameBits :: Value -> IO Bits
frameBits result = do
  observation <- either fail pure (parseObservation (encodeCanonical result))
  let (start, count) = frameExtent
  row <- case [r | r <- observationExtents observation, extentObservationBase r == start] of
    [r] -> pure r
    _ -> fail "stock report lacks the frame extent's executed row"
  let bit bitmap i = i `div` 8 < B.length bitmap && testBit (B.index bitmap (i `div` 8)) (i `mod` 8)
      expand bitmap = [bit bitmap i | i <- [0 .. count - 1]]
  pure (Bits (expand (extentObservationExecuted row)) (expand (extentObservationPassed row)) (expand (extentObservationFailed row)))

main :: IO ()
main = do
  args <- getArgs
  (imagePath, destination, binary, symbols, runner) <- case args of
    ["--image4", i, "--output", o, "--candidate", c, "--symbols", n, "--runner", r] -> pure (i, o, c, n, r)
    _ -> fail "usage: frame-step-cases --image4 IMAGE4 --output DIRECTORY --candidate IMAGE --symbols NM-SYMBOLS --runner NATIVE-RUNNER"
  image <- B.readFile imagePath
  ensure (digest image == "f2e2acab892dafeed85171f6870a411f0a2d5eae10921b86a24630d401dcff16") "image4 SHA256 differs"
  candidate <- loadCandidate binary symbols
  output <- makeAbsolute destination
  createDirectoryIfMissing True output
  let frameWords = [sum [fromIntegral (B.index image (o + k)) * 256 ^ k | k <- [0 .. 3]] :: Word32 | i <- [0 .. snd frameExtent - 1], let o = 0x006d7920 - 0x0061c400 + 4 * i]
      conditional w = w `shiftR` 28 < 0xe
  classes <- forM scenarios $ \s -> do
    stockPath <- emit output image Stock s
    ownedPath <- emit output image (Owned candidate) s
    reports <- forM [stockPath, ownedPath] $ \path -> do
      (_, result) <- runCase runner path
      B.writeFile (path ++ ".report") (encodeCanonical result)
      unless (str (get result "status") == "passed") (fail (path ++ ": " ++ str (get result "status")))
      observation <- either fail pure (parseObservation (encodeCanonical result))
      pure (result, observation)
    (stockReport, stockObserved, ownedReport, ownedObserved) <- case reports of
      [(a, b), (c, d)] -> pure (a, b, c, d)
      _ -> fail "two runs expected"
    let renderBytes observed = [bytes | (address, bytes) <- observationMemory observed, address == stateRegion]
        runnerEvents report = list (get (get report "runner") "events")
        -- The publisher frame differs from stock in its render calls, the bridge word R+0x130 and the visit words
        -- R+0x158/R+0x15c that the stubbed `0x6d724c` would write.
        (keptEvents, maskedState) = case scene s of
          NoScene -> (const True, id)
          EmptyScene _ ->
            ( \event -> str (get event "address") `elem` map addressText [optionA, handOffA, queueA]
            , \bytes -> put (0x130 + 4) (B.replicate 4 0) (put (0x158 + 4) (B.replicate 8 0) bytes) )
        sameEvents = filter keptEvents (runnerEvents stockReport) == filter keptEvents (runnerEvents ownedReport)
        sameState = map maskedState (renderBytes stockObserved) == map maskedState (renderBytes ownedObserved) && length (renderBytes stockObserved) == 1
    unless (sameEvents && sameState) (fail (name s ++ ": stock and owned runs differ"))
    bits <- frameBits stockReport
    pure (s, bits)
  let (start, count) = frameExtent
      address i = start + 4 * fromIntegral i
      union pick = foldr1 (zipWith (||)) [pick bits | (_, bits) <- classes]
      allExecuted = union executed
      allPassed = union passed
      allFailed = union failed
      unexecuted = [address i | (i, False) <- zip [0 :: Int ..] allExecuted]
      oneSided = [address i | (i, w) <- zip [0 :: Int ..] frameWords, conditional w, not (allPassed !! i && allFailed !! i)]
      perClass = [ object [ "class" .= name s, "executed_words" .= length (filter id (executed bits))
                          , "condition_passed" .= [addressText (address i) | (i, True) <- zip [0 :: Int ..] (passed bits), conditional (frameWords !! i)]
                          , "condition_failed" .= [addressText (address i) | (i, True) <- zip [0 :: Int ..] (failed bits), conditional (frameWords !! i)] ]
                 | (s, bits) <- classes ]
      summary = object
        [ "extent" .= object ["base" .= addressText start, "words" .= count]
        , "conditional_words" .= length (filter conditional frameWords)
        , "executed_words" .= length (filter id allExecuted)
        , "unexecuted" .= map addressText unexecuted, "one_sided_conditions" .= map addressText oneSided
        , "classes" .= perClass ]
  B.writeFile (output </> "coverage.json") (encodeCanonical summary)
  forM_ [("unexecuted", unexecuted), ("one-sided", oneSided)] $ \(what, missing) ->
    unless (null missing) (fail ("frame extent " ++ what ++ " words: " ++ unwords (map addressText missing)))
  putStrLn (show (length classes) ++ " frame-step classes, stock and owned passed; " ++ show (length (filter id allExecuted)) ++ "/" ++ show count
    ++ " words executed, " ++ show (length (filter conditional frameWords)) ++ " conditional words with both outcomes")
