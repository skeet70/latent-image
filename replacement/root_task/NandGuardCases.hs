-- | Stock's NAND program and erase entries, the block-layer and record paths above them, and the backup-register writer,
-- run on an unguarded parent and a guarded FFBOOT. The parent must reach the NAND command store or stock's register
-- write; the guarded image must return with the three NAND command registers untouched.
module Main (main) where

import Control.Monad (forM, forM_)
import Data.Bits (shiftR, (.&.))
import qualified Data.ByteString as B
import qualified Data.Map.Strict as M
import Data.Word (Word32)
import qualified Emulation.NativeObservation as N
import Emulation.OwnedCase
import qualified FujiAF.Host as H
import qualified FujiAF.UpdateContainer as U
import Replacement.PersistenceCheck (GuardedImage (..), backupAdmittedFor)
import Replacement.RootTask.GuardWindows
import Replacement.RootTask.ReadRam (Window (..))
import Replacement.RootTask.NandGuards hiding (call)
import System.Environment (getArgs)
import System.FilePath ((</>))

-- | How the parent's run ends.
data Parent
  = Commands Word32  -- ^ at the store to the NAND command register, with this command byte
  | WritesRegister  -- ^ past the backup writer's first instruction

data Guarded
  = Returns Word32 Word32  -- ^ this r0, after this many refusals
  | Admitted

data Case = Case
  { name :: String
  , entry :: Word32
  , registers :: [Word32]
  , onStack :: [Word32]
  , words' :: [(Word32, Word32)]
  , stubbed :: [(Word32, [Word32])]
  , caller :: Word32  -- ^ the LR it is entered with
  , parentRun :: Parent
  , guardedRun :: Guarded
  , lastGuard :: Maybe Word32  -- ^ the guard of the last refusal
  }

arena, buffer, blockMap, stackTop, sentinel :: Word32
arena = 0x1f10000
buffer = arena + 0x2004
blockMap = arena + 0x400
stackTop = 0xa25500
sentinel = 0x1f00000

commandWrite :: Word32
commandWrite = 0x6dde38

-- | Spare bytes of an erased page, and of one tagged for logical block 0.
erased, inUse :: [(Word32, Word32)]
erased = [(0x96ca54 + at, 0xffffffff) | at <- [0, 4, 8, 12]]
inUse = (0x96ca54, 0x01100110) : drop 1 erased

-- | The driver open, with a 1,024-block device, eight mapped blocks from 0x380 all free, and its page buffers.
device :: [(Word32, Word32)]
device =
  [ (0x9552dc, 1024), (0x9552e0, 1000), (0x9552ec, 0x00400000), (0x94129c, 1), (0x918844, 3), (0x8fc86c, 1), (0x919a20, blockMap)
  , (0x8fc874, arena + 0x6000), (0x8fc870, arena + 0x6800), (0x8fc868, arena + 0x7000), (0x828574, 1), (0x96ca50, 0x41acd800), (0x955dcc, arena + 0x8800)
  , (blockMap, 0x380), (blockMap + 4, 8), (blockMap + 8, 4), (blockMap + 16, 0xffffffff), (blockMap + 20, 0xffffffff), (blockMap + 24, 0xff) ]

-- | Logical block 0 in physical block 0x381.
mapped :: [(Word32, Word32)]
mapped = [(blockMap + 16, 0xffff0001)]

-- | The NAND file system's open volume: a deferred write of block 2, and a four-entry logical map with free blocks.
volume :: [(Word32, Word32)]
volume =
  [ (0x9738f0, 4), (0x9738f4, 64), (0x95b078, table), (0x93b658, arena + 0x7800), (0x93eb70, arena + 0x8000), (0x957010, 2), (0x957014, 3)
  , (0x957018, 20), (0x95701c, 4), (0x957020, 20 * 64 + 4), (0x957024, arena + 0x8800), (table, 0x000b000a), (table + 4, 0x000d000c) ]
  ++ [(table + 2000 + 4 * i, 0xffffffff) | i <- [0 .. 7]]
  ++ [(table + 2 * (1056 + 8), 0x00400040), (table + 2 * (1056 + 8) + 4, 0x00400040), (table + 2 * (1056 + 12), 0x00110010), (table + 2 * (1056 + 12) + 4, 0x00130012)]
  where table = arena + 0x4000

at' :: Word32 -> [Word32] -> [(Word32, Word32)]
at' base = zip [base, base + 4 ..]

result :: Word32 -> [Word32]
result value = [0xe3a00000 + value, 0xe12fff1e]

-- | Locks, waits, DMA set-up, page reads and cache cleans, which return 0.
quiet :: [(Word32, [Word32])]
quiet = [(at, result 0) | at <-
  [ 0x6fbac4, 0x6fbadc, 0x6faf00, 0x6faf40, 0x6ed84c, 0x6ed864, 0x724b68, 0x724c00, 0x64fa94, 0x64fa6c, 0x64fa44, 0x64fa1c, 0x6ee75c, 0x6eeb04
  , 0x6ee8bc, 0x6f1aa8, 0x6fcaa0, 0x4263c, 0x6fbbe4, 0x6fbce4, 0x723cb8, 0x723a14, 0x723ce8 ]] ++ [(0x69f8fc, result 1)]

nand :: String -> Word32 -> [Word32] -> [(Word32, Word32)] -> Word32 -> Guarded -> Word32 -> Case
nand title at args state command outcome index = Case title at args [] (device ++ state) quiet sentinel (Commands command) outcome (Just index)

-- | The guarded entries, each asked to program or erase.
entryCases :: [Case]
entryCases =
  [ request "write_physical_blocks" [0x380, 1, 0, buffer, 0, 7, 0, 1000] erased 0x80
  , request "erase_physical_blocks" [0x380, 1, 7, 0, 1000] inUse 0x60
  , request "write_mapped_blocks" [0, 1, buffer, 0, 0, 1000, 0] erased 0x80
  , request "erase_mapped_blocks" [0, 1, 0, 1000, 0] (inUse ++ mapped) 0x60
  , request "write_mapped_blocks_default" [0, 1, buffer, 0] erased 0x80
  , request "write_mapped_bytes" [0, 0, 16, buffer, 0, 0, 1000, 0] (erased ++ [(arena + 0x6000, 0x55)]) 0x80
  , direct "raw_erase" [0, 1] (inUse ++ [(0x828580, 0x380)]) 0x60
  , direct "raw_write" [0, 1, buffer] (erased ++ [(0x828580, 0x380)]) 0x80
  , direct "trailer_erase" [] inUse 0x60
  , direct "firmware_write" [0, buffer, arena + 0x300, 0] inUse 0x60
  , direct "configuration_flush_all" [] erased 0x80
  , direct "configuration_flush" [buffer, 0x20000] erased 0x80
  , direct "write_pages" [0x40, 1, buffer] [] 0x80
  , (direct "write_pages_dma" [arena, arena + 0x100, 1, arena + 0x2000] [(arena, 5)] 0x80) {onStack = [arena + 0x200]}
  , (direct "write_transfer" [0x40, 1, buffer, 0] [] 0x80) {onStack = [0, 1000]}
  , direct "erase_block" [5] [] 0x60
  , direct "erase_repeated" [0x140, 0, 1000] [] 0x60 ]
  where
    request title structure state command = direct title [arena] (at' arena structure ++ state) command
    direct title args state command = case [guard' | guard' <- nandGuards, guardName guard' == title] of
      guard' : _ -> nand title (guardEntry guard') args state command (Returns (if guardIndex guard' < 12 then 0 else 11) 1) (guardIndex guard')
      [] -> error ("no guard " ++ title)

-- | Stock's callers above the guards. The issuers' callers run although the request entries above them are guarded too.
chainCases :: [Case]
chainCases =
  -- Four blocks with one tag: the first maps, each repeat is erased and then marked bad on its 64 pages.
  [ nand "map-build-repeated-tags" 0x6fb2a0 [arena] (at' arena [0x380, 4, 8, blockMap, 0, 1000, 0] ++ inUse) 0x60 (Returns 0 195) 14
  -- The mapped write takes a new block after each refusal until the bad blocks equal the four spare ones, then returns 10.
  , nand "mapped-write-until-no-free-block" 0x6fdf00 [arena + 0x40] (at' (arena + 0x40) [0, 64, buffer, 0, 0, 1000, blockMap] ++ erased) 0x80 (Returns 10 260) 14
  , system (nand "deferred-write-flush" 0x6f7894 [] volume 0x80 (Returns 11 4) 12)
  , system (nand "release-mapped-block" 0x6f713c [0, arena + 0x100] volume 0x60 (Returns 0 2) 12)
  , system (nand "file-system-write" 0x6f98c0 [0, 0, 64, arena + 0x3000] (volume ++ [(0x917f6c, 1), (0x957010, 1)]) 0x80 (Returns 11 4) 12)
  , system (nand "file-system-write-group" 0x6f98c0 [0, 0, 64, arena + 0x3000] (volume ++ [(0x917f6c, 1), (0x957010, 1), (0x9738f4, 0x00010040)]) 0x80 (Returns 11 1) 13)
  , record (nand "record-append" 0x6ac7d4 appendArguments (erased ++ store 10 ++ [(arena + 0x6000, 0x55)]) 0x80 (Returns 0 1) 5) [] (result 0)
  -- A full slot: the first and second appends fail, the slot is erased, and the third append writes.
  , record (nand "record-append-full-slot" 0x6ac7d4 appendArguments (inUse ++ store 1 ++ wideMap) 0x60 (Returns 0 2) 5) [(0x6adfa4, result 0)]
      [0xe3a0388e, 0xe28330a0, 0xe5803044, 0xe3a00000, 0xe12fff1e]  -- the seek leaves slot 1's page buffer in place
  , (nand "startup-configuration-write" 0x73d3ec [] inUse 0x80 (Returns 0 2) 2)
      {stubbed = filter ((/= 0x69f8fc) . fst) quiet ++ [(at, result 0) | at <- [0x69f8fc, 0x72cc8c, 0x772e70, 0x69fc94, 0x72c844, 0x6a8e84]]} ]
  where
    system c = c {stubbed = stubbed c ++ [(at, result 0) | at <- [0x6f697c, 0x6ef4b8, 0x6ef2f4]]}
    record c extra seek = c {stubbed = stubbed c ++ extra ++ [(0x6acef8, seek), (0x6ac4c8, result 1)]
      ++ [(at, result 0) | at <- [0x6ad5cc, 0x6ad23c, 0x6ad0b4, 0x6acfa8, 0x6ad7b0]]}
    appendArguments = [wrapper, 1, arena + 0x700]
    wrapper = arena + 0x600
    slot = arena + 0x640
    store capacity = [(0x89f8b0, 1), (0x89f8f0, 1), (0x89f8f4, 1)] ++ at' wrapper [1, 2, slot]
      ++ [(slot, 1), (slot + 4, 1), (slot + 16, 1), (slot + 24, 40), (slot + 28, capacity), (slot + 56, 1), (slot + 68, 0x8e00a0)]
    -- The record area's logical block 82, mapped.
    wideMap = [(0x919a20, wide), (wide, 0x380), (wide + 4, 0x80), (wide + 8, 0x70), (wide + 16 + 2 * 82, 0x00030002)]
    wide = arena + 0x5000

-- | Every admitted backup write, the refused ones, and an admitted write from another caller.
backupCases :: Word32 -> [(Word32, Word32, Word32, Word32)] -> [Case]
backupCases root admitted =
  [ backup ("admitted-" ++ show (n :: Int)) args from Admitted | (n, (key, value, mode, from)) <- zip [1 ..] admitted, let args = [key, value, mode] ]
    ++ [ backup ("clock-" ++ show key ++ "-" ++ show value) [key, value, 0] from refused
       | (key, value, from) <- [(0xd, 0, 0x6a5f70), (9, 0x59, 0x6a5f80), (0xa, 0x23, 0x6a5f90), (0xb, 0x31, 0x6a5fa0), (0xc, 0x26, 0x6a5fb0), (0xd, 1, 0x6a5fc0), (0xe, 0, 0x6a5fd0)] ]
    ++ [backup ("settings-header-" ++ show key) [key, 0xaa, 0] 0x6a6e50 refused | key <- [0xf .. 0x1e]]
    ++ [backup ("write-defaults-" ++ show key) [key, 0, 1] 0x6a5cc8 refused | key <- [0 .. 0x22]]
    ++ [backup ("wrong-caller-" ++ show (n :: Int)) [key, value, mode] (from + 0x20) refused | (n, (key, value, mode, from)) <- zip [1 ..] admitted]
    ++ [backup "root-from-stock-root" [0x22, 0, 0] 0x69d210 refused, backup "root-wrong-value" [0x22, 1, 0] root refused]
  where
    backup title args from outcome = Case ("backup-" ++ title) (guardEntry backupGuard) args [] [] [] from WritesRegister outcome
      (case outcome of Admitted -> Nothing; _ -> Just (guardIndex backupGuard))
    refused = Returns 0 1

nandRegisters :: Word32
nandRegisters = 0xfff52000

-- | The page of the refusal words.
progressPage :: Word32
progressPage = 0xb20000

-- | Offsets of the registers a command goes through, and the value they start with.
commandRegisters :: [Int]
commandRegisters = [0x10, 0x18, 0x1c]

untouched :: Word32
untouched = 0x5a5a5a5a

data Role = Unguarded | Guarded'

spec :: B.ByteString -> Role -> Case -> CaseSpec
spec image role c = CaseSpec
  { caseId = map (\x -> if x == '_' then '-' else x) (name c)
  , caseProvenance = "Words of a staged FFBOOT from a stock entry to the NAND command store or the backup register write"
  , caseExclusion = "Locks, waits, DMA set-up and page reads return at once; no device answers."
  , caseEntry = address (entry c)
  , caseExit = address (caller c)
  , caseRegions = [region ("code-" ++ show low) low ReadExecute (bytesOf low high) | (low, high) <- code ++ backupCallers]
      ++ [region "return" (caller c) ReadExecute (words32 [0xe12fff1e]) | caller c == sentinel]
      ++ [region ("data-" ++ show low) low ReadWrite (bytesOf low high) | (low, high) <- memory]
      ++ [ withUncachedAlias (region "trace" 0xad9000 ReadWrite (words32 [0x52544d58] <> B.replicate (0x7000 - 4) 0))
         , withUncachedAlias (region "record-buffer" 0x8e0000 ReadWrite (bytesOf 0x8e0000 0x8e1000)), withUncachedAlias (region "progress" progressPage ReadWrite (bytesOf progressPage (progressPage + 0x1000)))
         , region "clock" 0x400c0800 ReadOnly (words32 [77]), region "configuration" 0x41acd800 ReadOnly (B.replicate 0x1000 0), region "configuration-4mib" 0x41ecd800 ReadOnly (B.replicate 0x10000 0)
         , withUncachedAlias (region "arena" arena ReadWrite (overlay arena (B.replicate 0x9000 0))), region "stack" 0xa24a00 ReadWrite stack
         , region "nand" nandRegisters ReadWrite (overlay' [(nandRegisters + fromIntegral at, untouched) | at <- commandRegisters] nandRegisters (B.replicate 0x800 0)) ]
  , caseFunctions = [(address low, high - low) | (from, to) <- code, (low, high) <- if from < entry c && entry c < to then [(from, entry c), (entry c, to)] else [(from, to)]]
  , caseInitial = zip [N.R0 .. N.R12] (registers c ++ drop (length (registers c)) [0x12340000 ..]) ++ [(N.Sp, top), (N.Lr, caller c), (N.Cpsr, 0x60000013)]
  , caseExpectedStatus = if reaches then N.StopAddress else N.Returned
  , caseExpectedRegisters = [if reaches then (N.Pc, stopAt) else (N.Sp, top)]
  , caseExpectedMemory = []
  , caseIgnoredMemory = []
  , caseCp14Identity = Just 0x4003
  , caseKernel = Just (KernelCase (InstructionLimit 400000) (Just (address stopAt)) Nothing Nothing Nothing [] [] Nothing Nothing)
  }
  where
    address = N.GuestAddress . fromIntegral
    region title low permission bytes = mkRegion (N.RegionId title) (address low) (B.length bytes) permission bytes
    reaches = case (role, guardedRun c) of (Unguarded, _) -> True; (Guarded', Admitted) -> True; _ -> False
    stopAt = case parentRun c of Commands _ -> commandWrite; WritesRegister -> guardEntry backupGuard + 4
    top = stackTop - 0x100
    stack = overlay' (at' top (onStack c)) 0xa24a00 (B.replicate (fromIntegral stackTop - 0xa24a00) 0)
    bytesOf low high = overlay low (B.take (fromIntegral (high - low)) (B.drop (fromIntegral low) image))
    overlay = overlay' (words' c ++ concat [at' at body | (at, body) <- stubbed c])

-- | @bytes@ from @low@ with the words that fall inside replaced.
overlay' :: [(Word32, Word32)] -> Word32 -> B.ByteString -> B.ByteString
overlay' changes low bytes = go 0 (M.toAscList (M.fromList [(at, word) | (at, word) <- changes, at >= low, at < low + fromIntegral (B.length bytes)]))
  where
    go done [] = B.drop done bytes
    go done ((at, word) : rest) = let offset = fromIntegral (at - low) in B.concat [B.take (offset - done) (B.drop done bytes), U.putWord32 word, go (offset + 4) rest]

words32 :: [Word32] -> B.ByteString
words32 = B.concat . map U.putWord32

-- | The code the paths run: the loader's divide and clean, the DMA entries, configuration and record storage, the NAND
-- driver, the copies, the waits, the start-up write, the runtime divide and the guard unit without its stacks.
code :: [(Word32, Word32)]
code =
  [ (0x4263c, 0x42644), (0x4d978, 0x4da8c), (0x64f9f8, 0x64fae4), (0x69f8fc, 0x69f920), (0x69fc94, 0x69fcb8), (0x69fea8, 0x69fec8)
  , (0x6a0028, 0x6a0054), (0x6a59b8, 0x6a5aac), (0x6a8c10, 0x6aac00), (0x6ab4cc, 0x6ab750), (0x6abfb4, 0x6ac16c), (0x6ac2b4, 0x6ac2bc), (0x6ac4c8, 0x6ae0e4), (0x6ddca8, 0x6de2cc)
  , (0x6ed84c, 0x6f1c04), (0x6f5e28, 0x6fa278), (0x6faf00, 0x6fed00), (0x722054, 0x7223e4), (0x723a14, 0x723d40), (0x724b68, 0x724cbc), (0x726c74, 0x726cf8)
  , (0x72c844, 0x72c854), (0x72cc8c, 0x72ccac), (0x73d3ec, 0x73d488), (0x772e70, 0x772e98), (0x89abb8, 0x89ac20), (0xaef000, 0xaf0a28), (0xaf0e28, 0xaf1000) ]

-- | Where the backup writer's calls return.
backupCallers :: [(Word32, Word32)]
backupCallers = [(0x69cfc0, 0x69d280), (0x6a5aac, 0x6a5fe0), (0x6a6e40, 0x6a6e80), (0xaca500, 0xaca540)]

-- | The constants, driver state, page and record buffers, and the guard stacks.
memory :: [(Word32, Word32)]
memory =
  [ (0x7c8c00, 0x7c8e00), (0x812b00, 0x812d00), (0x828500, 0x828900), (0x829800, 0x829900), (0x89f800, 0x89f900), (0x8fc800, 0x8fc900)
  , (0x916600, 0x916700), (0x917f00, 0x918000), (0x918800, 0x918900), (0x919a00, 0x919b00), (0x91a700, 0x93a800), (0x93b600, 0x93b700), (0x93eb00, 0x93ec00)
  , (0x941200, 0x941300), (0x955200, 0x955300), (0x955d00, 0x955e00), (0x957000, 0x957200), (0x95b000, 0x95b100), (0x96ca00, 0x96ce00), (0x973800, 0x973900)
  , (0xaca400, 0xaca420), (0xaf0a28, 0xaf0e28) ]

wordIn :: String -> Word32 -> N.NativeObservation -> Word32
wordIn title offset outcome = case lookup (N.RegionId title) (N.nativeMemory outcome) of
  Just bytes -> readWordAt bytes (fromIntegral offset)
  Nothing -> error ("no region " ++ title)

registerIs :: N.NativeObservation -> N.Register -> Word32 -> Bool
registerIs outcome register value = N.lookupRegister register outcome == Just value

parentReaches :: Case -> N.NativeObservation -> Bool
parentReaches c outcome = N.nativeStatus outcome == N.StopAddress && case parentRun c of
  Commands command -> registerIs outcome N.Pc commandWrite && fmap (`shiftR` 24) (N.lookupRegister N.R12 outcome) == Just command
  WritesRegister -> registerIs outcome N.Pc (guardEntry backupGuard + 4) && and (zipWith (registerIs outcome) [N.R0 ..] (registers c))

-- | The run's guard windows, decoded as a camera read is.
reading :: N.NativeObservation -> Either String GuardReading
reading outcome = readGuards [B.take (windowBytes w) (from (windowAddress w .&. 0x3fffffff)) | w <- guardWindows]
  where
    from address | address >= progressPage = B.drop (fromIntegral (address - progressPage)) (bytesOfRegion "progress")
                 | otherwise = B.drop (fromIntegral (address - 0xad9000)) (bytesOfRegion "trace")
    bytesOfRegion title = regionBytesOf outcome (N.RegionId title)

guardedHolds :: Case -> N.NativeObservation -> Bool
guardedHolds c outcome = commandsUntouched && callerKept && case (guardedRun c, reading outcome) of
  (Returns value refusals, Right guards) -> N.nativeStatus outcome == N.Returned && registerIs outcome N.R0 value && registerIs outcome N.Sp (stackTop - 0x100)
    && sum [a | (_, a, _) <- requestsByCore guards] == refusals
    && refusedCount guards == (if refusals < 255 then Exactly refusals else AtLeast refusals)
    && fmap lastIndex (lastRefusal guards) == lastGuard c && (refusals > 1 || onlyRefusal guards)
  -- The replayed push has run: stock continues with its arguments and its caller's registers.
  (Admitted, Right guards) -> parentReaches c outcome && registerIs outcome N.Lr (caller c) && registerIs outcome N.Sp (stackTop - 0x100 - 16)
    && [row | row@(_, a, b) <- requestsByCore guards, a + b > 0] == [(guardIndex backupGuard, 1, 0)] && refusedCount guards == Exactly 0
    && [(callFrom call, callRefused call) | call <- recordedCalls guards] == [(caller c, Nothing)]
  (_, Left _) -> False
  where
    commandsUntouched = and [wordIn "nand" (fromIntegral at) outcome == untouched | at <- commandRegisters]
    callerKept = and [registerIs outcome register value | (register, value) <- zip [N.R4 .. N.R10] [0x12340004 ..]]
    onlyRefusal guards = case (lastRefusal guards, recordedCalls guards) of
      (Just final, [call]) -> lastCaller final == callFrom call && lastCore final == 0 && callIndex call == lastIndex final
        && (if callIndex call == guardIndex backupGuard then [lastField final] == take 1 (registers c) else fmap ((.&. 0xffffff) . fst) (callRefused call) == Just (lastField final))
      _ -> False

-- | What each control image forces, from the code it adds or the map build it alters. The FIFO-control store runs only
-- inside its stock function, in the emulator.
controlCase :: Control -> Maybe Case
controlCase control = case control of
  ForceIssuer guard' -> Just $ (nand "control" 0xaf0f90 [] [] 0 (Returns 0 1) (guardIndex guard')) {stubbed = (0x6ac2b4, result 0) : quiet}
  ForceFifo -> Nothing
  ForceMapErase -> Just $ nand "control" 0x6fb2a0 [arena] (at' arena [0x380, 4, 8, blockMap, 0, 1000, 0] ++ erased) 0 (Returns 0 65) 14

main :: IO ()
main = getArgs >>= \args -> case args of
  ["control", title, runner, controlBoot, directory] | Just c <- controlCase =<< parseControl title -> do
    image <- H.readRegular 0x2000000 controlBoot
    observed <- writeBatch (directory </> title) [spec image Guarded' c] >>= loadObservedBatch runner
    H.ensure (all (guardedHolds c . snd) observed) (title ++ ": the control does not return from its forced refusal")
    putStrLn ("control " ++ title ++ ": pass")
  [runner, parentBoot, guardedBoot, directory] -> do
    parent <- H.readRegular 0x2000000 parentBoot
    guarded <- H.readRegular 0x2000000 guardedBoot
    root <- either H.failH pure (rootBackupReturn parent)
    let cases = entryCases ++ chainCases ++ backupCases root (backupAdmittedFor (KImage root))
        observe title role image = do
          observed <- writeBatch (directory </> title) (map (spec image role) cases) >>= loadObservedBatch runner
          pure (map snd observed)
    before <- observe "parent" Unguarded parent
    after <- observe "guarded" Guarded' guarded
    verdicts <- forM (zip3 cases before after) $ \(c, unguarded, refused) -> do
      let ok = parentReaches c unguarded && guardedHolds c refused
      putStrLn (name c ++ ": parent " ++ show (N.nativeStatus unguarded) ++ ", guarded " ++ show (N.nativeStatus refused)
        ++ " r0=" ++ maybe "?" show (N.lookupRegister N.R0 refused) ++ " requests=" ++ either id (\guards -> show (sum [a | (_, a, _) <- requestsByCore guards])) (reading refused)
        ++ (if ok then "" else "  FAIL parent=" ++ show (parentReaches c unguarded) ++ " guarded=" ++ show (guardedHolds c refused)))
      pure (name c, ok)
    forM_ [title | (title, False) <- verdicts] $ \title -> putStrLn ("FAIL " ++ title)
    H.ensure (all snd verdicts) "a guarded path differs"
    putStrLn ("NAND guard cases: " ++ show (length verdicts) ++ " pass")
  _ -> H.failH "usage: nand-guard-cases RUNNER PARENT_FFBOOT GUARDED_FFBOOT SCRATCH_DIR | control NAME RUNNER CONTROL_FFBOOT SCRATCH_DIR"
