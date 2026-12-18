module Main (main) where

import Control.Monad (forM_, unless)
import qualified Data.ByteString as B
import Data.Word (Word32)
import qualified Emulation.NativeObservation as N
import Emulation.OwnedCase
import qualified FujiAF.FirstStage as F
import qualified FujiAF.Host as H
import qualified FujiAF.UpdateContainer as U
import System.Environment (getArgs)

data Lane = Initializer | Ui deriving (Eq)
newtype OutcomeWord = OutcomeWord Word32

data Probe = Probe
  { probeName :: String
  , entryPc :: Word32
  , exitPc :: Word32
  , incoming :: OutcomeWord
  , beforeWords :: [Word32]
  , afterWords :: [Word32]
  , lane :: Lane
  }

cases :: [Probe]
cases = [rejected pc stage | (pc,stage) <- checks] ++
  [ ui "first-issue" 0xc23214 0xdb5124 0x12340000 [3,0,0,0,0,0,0,0] [3,0,1,42,0,0,0,0]
  , ui "first-failed-return" 0xc23218 0xc2321c 0xfffffff9 [3,0,1,42,0,0,0,0] [3,0,2,42,0xfffffff9,0,0,0]
  , ui "last-return" 0xc23218 0xc2321c 0 [4,0,127,42,0,0x810,0,0] [4,0,128,42,0,0x810,0,0]
  , ui "capped-issue" 0xc23214 0xdb5124 0x12340000 [4,0,128,42,0,0x810,0,0] [4,0,128,42,0,0x810,0,0]
  , ui "capped-return" 0xc23218 0xc2321c 3 [4,0,128,42,0,0x810,0,0] [4,0,128,42,0,0x810,0,0]
  , ui "av-refusal" 0xbfb174 0xbfb178 7 [1,0,0,0,0,0,0,0] [2,7,0,0,0,0,0,0]
  ]
  where
    checks = [(0xd985c8,3),(0xd985ec,5),(0xd985fc,6),(0xd98610,7),(0xd9861c,8),(0xd98628,9)
             ,(0xd98634,10),(0xd98648,12),(0xd98654,13),(0xd98660,14),(0xd9866c,15)]
    rejected pc stage = Probe ("initializer-reject-" ++ show stage) pc 0xd98674 (OutcomeWord 0xfffffff9)
      [stage-1,1,11,0,0,0,0,0] [0x80000000+stage,1,11,0,0,0,0xfffffff9,0] Initializer
    ui name pc stop status before after = Probe name pc stop (OutcomeWord status) before after Ui

addr :: Word32 -> N.GuestAddress
addr = N.GuestAddress . fromIntegral

ram :: String -> Word32 -> Permission -> B.ByteString -> CaseRegion
ram name at permission bytes = mkRegion (N.RegionId name) (addr at) (B.length bytes) permission bytes

wordsLE :: [Word32] -> B.ByteString
wordsLE = B.concat . map U.putWord32

mkCase :: B.ByteString -> Word32 -> Word32 -> Probe -> CaseSpec
mkCase image codeStart receipt probe = CaseSpec
  { caseId = probeName probe
  , caseProvenance = "Exact staged native SD startup receipt and linked caller words"
  , caseExclusion = "Synthetic incoming result and tick; no RTOS service executes in the isolated branch cases."
  , caseEntry = addr (entryPc probe)
  , caseExit = addr returnSentinel
  , caseRegions = [ram ("code-" ++ show pc) pc ReadExecute bytes | (pc,bytes) <- code]
    ++ [ram "receipt" (receipt + 0x40000000) ReadWrite start,
        ram "stack" 0xa24a00 ReadWrite (B.replicate 3072 0xa5),
        ram "core0-tick" 0x400c0800 ReadOnly (wordsLE [42]),
        ram "return-sentinel" returnSentinel ReadExecute (wordsLE [0xe12fff1e])]
  , caseFunctions = [(addr pc,fromIntegral (B.length bytes)) | (pc,bytes) <- code]
  , caseInitial = [(N.R0,status),(N.R1,0x12340004),(N.Sp,sp),(N.Lr,returnSentinel),(N.Cpsr,0x60000013)] ++
      preserved ++ [(N.R2,0x12340002),(N.R3,0x12340003),(N.R12,0x1234000c)]
  , caseExpectedStatus = N.StopAddress
  , caseExpectedRegisters = [(N.R0,status),(N.Sp,sp),(N.Lr,resume),(N.Pc,exitPc probe),(N.Cpsr,flags)] ++ preserved ++
      [(N.R1,0x12340004) | probeName probe == "av-refusal"]
  , caseExpectedMemory = [(N.RegionId "receipt",finish)]
  , caseIgnoredMemory = []
  , caseCp14Identity = Nothing
  , caseKernel = Just (KernelCase (InstructionLimit 200) (Just (addr (exitPc probe))) Nothing Nothing Nothing [] [] Nothing Nothing)
  }
  where
    OutcomeWord status = incoming probe
    sp = if lane probe == Initializer then 0xa25598 else 0xa25550
    returnSentinel = 0x32000000
    resume = if lane probe == Initializer || entryPc probe == 0xc23214 then entryPc probe + 4 else returnSentinel
    flags
      | lane probe == Initializer = 0xa0000013
      | probeName probe == "av-refusal" = 0x20000013
      | otherwise = 0x60000013
    preserved = [(reg, 0x12340000 + fromIntegral (fromEnum reg)) | reg <- [N.R4 .. N.R11]]
    section pc n = (pc, B.take n (B.drop (fromIntegral pc) image))
    code = section codeStart (fromIntegral (receipt - codeStart)) :
      if lane probe == Initializer then [section (entryPc probe) (fromIntegral (0xd98678-entryPc probe))] else
        case (entryPc probe, exitPc probe) of
          (0xc23214, 0xdb5124) -> [section 0xc23214 4, section 0xdb5124 4]
          (0xc23218, 0xc2321c) -> [section 0xc23218 8]
          _ -> [section 0xbfb174 8]
    initialLane = wordsLE (beforeWords probe)
    finalLane = wordsLE (afterWords probe)
    emptyInit = wordsLE (0 : 1 : replicate 6 0)
    emptyUi = B.replicate 32 0
    (start, finish) = if lane probe == Initializer
      then (initialLane <> emptyUi, finalLane <> emptyUi)
      else (emptyInit <> initialLane, emptyInit <> finalLane)

main :: IO ()
main = getArgs >>= \args -> case args of
  [runner, ffboot, symbols, directory] -> do
    image <- H.readRegular 0x2000000 ffboot
    linked <- H.readRegular 0x10000 symbols >>= either H.failH pure . F.parseSymbols
    let at name = F.symbolAddress <$> either H.failH pure (F.lookupSymbol linked name)
    start <- at "xm1_receipt_init_enter"
    receipt <- at "XM1_STARTUP_RECEIPT"
    H.ensure (start < receipt && receipt `mod` 32 == 0 && toInteger receipt + 64 <= toInteger (B.length image))
      "startup receipt does not follow its linked code"
    let specs = map (mkCase image start receipt) cases
    batch <- writeBatch directory specs
    observed <- loadObservedBatch runner batch
    unless (map fst observed == map (CaseId . caseId) specs) (H.failH "startup receipt case order differs")
    forM_ (zip specs observed) $ \(spec,(_, outcome)) -> do
      let badRegisters = [(reg, actual, value) | (reg,value) <- caseExpectedRegisters spec,
                          let actual = N.lookupRegister reg outcome, actual /= Just value]
          badMemory = [name | (name,bytes) <- caseExpectedMemory spec, lookup name (N.nativeMemory outcome) /= Just bytes]
      H.ensure (N.nativeStatus outcome == caseExpectedStatus spec && null badRegisters && null badMemory)
        (caseId spec ++ ": " ++ show (N.nativeStatus outcome, badRegisters, badMemory))
      putStrLn (caseId spec ++ ": pass")
  _ -> H.failH "usage: startup-receipt-cases RUNNER FFBOOT SYMBOLS SCRATCH_DIR"
