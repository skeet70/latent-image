{-# LANGUAGE OverloadedStrings #-}

-- | card-create-suite RUNNER IMAGE4 CARDS UNIT_ELF CONTROL_ELF OUTPUT
--
-- Stock's file open over the synthetic cards, as X-M1 1.50 has it and with `//replacement/card_create` in place. The unit
-- must answer 21 for every taken name below `DCIM` and leave the card's bytes alone. Every other open must end as stock's
-- does, with the same card. The control asks stock's search alone and must open over another spelling.
module Main (main) where

import qualified ArmElf as E
import Cases
import Control.Monad (forM, forM_, unless)
import Data.Aeson (Value, encode, object, (.=))
import Data.Bits (shiftL, shiftR, (.&.), (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import qualified Data.ByteString.Lazy as BL
import Data.Maybe (fromMaybe)
import Data.Word (Word32)
import Emulation.Sha256 (sha256, sha256Hex)
import Replacement.FileService.Native
import System.Directory (createDirectoryIfMissing, doesPathExist)
import System.Environment (getArgs, lookupEnv)
import System.Exit (exitFailure)
import System.FilePath ((</>))

data Unit = Unit {unitName :: String, unitElf :: E.Elf, unitGuard, unitQuestion :: Word32}

loadUnit :: String -> FilePath -> IO Unit
loadUnit name path = do
  elf <- B.readFile path >>= either fail pure . E.parseElf
  let symbol wanted = case [E.symbolValue s | s <- E.elfSymbols elf, E.symbolName s == wanted] of
        [at] -> pure (fromIntegral at)
        _ -> fail (path ++ ": no single " ++ wanted)
  Unit name elf <$> symbol "create_guard" <*> symbol "xm1_card_name_free"

-- | Where `card-create.ld` links the unit, and the three words it puts into stock's open.
unitStart :: Word32
unitStart = 0xf07de8
changedWords :: [Word32]
changedWords = [0x701634, 0x7018ec, 0x7018fc]

put :: Word32 -> B.ByteString -> B.ByteString -> B.ByteString
put at part bytes = let place = fromIntegral (at - 0x4d000) in B.take place bytes <> part <> B.drop (place + B.length part) bytes

-- | Stock's image with the writing stand-ins, and with the unit's words for an owned role.
imageFor :: Card -> B.ByteString -> Maybe Unit -> B.ByteString
imageFor card image4 unit = foldl (\bytes (at, part) -> put at part bytes) (cardImage card image4 B.empty) (writes ++ maybe [] changed unit)
  where
    writes = [(at, words32le code) | (at, code) <- writeStandIns]
    changed owned = [(at, B.pack [fromMaybe 0 (E.byteAt (unitElf owned) (at + byte)) | byte <- [0 .. 3]]) | at <- changedWords]

writeStandIns :: [(Word32, [Word32])]
writeStandIns =
  [ (0x6f5120, [0xe92d47f0, move 0xe3000000 (cardBase .&. 0xffff), move 0xe3400000 (cardBase `shiftR` 16), 0xe08cc481, 0xe1a02482, 0xe8b347f0, 0xe8ac47f0, 0xe2522020, 0x1afffffb, 0xe3a00000, 0xe8bd87f0])
  , (0x706150, done), (0x70618c, done), (0x72088c, done), (0x720db8, done), (0x7061a8, [0xe3a00000, 0xe5810000, 0xe12fff1e]) ]
  where
    done = [0xe3a00000, 0xe12fff1e]
    move opcode part = opcode .|. ((part .&. 0xf000) `shiftL` 4) .|. 0xc000 .|. (part .&. 0xfff)

codeFor :: Card -> Unit -> Code
codeFor card unit = base
  { codeExtents = [("create", Extent unitStart (unitGuard unit))]
  , codeRetained = [entry | entry@(name, _) <- codeRetained base, name /= "card"] ++ [("sector-writes", Extent 0x6f5100 0x6f5200), ("file-seek", Extent 0x6ff138 0x6ff2b4)]
  , codeRetainedFunctions = codeRetainedFunctions base ++ [(at, 4 * fromIntegral (length code)) | (at, code) <- writeStandIns] ++ openFunctions }
  where base = cardCode card B.empty

openFunctions :: [(Word32, Word32)]
openFunctions =
  [ (0x6ff138, 380), (0x701634, 1696), (0x701fb8, 76), (0x702004, 84), (0x702058, 124), (0x7020d4, 40), (0x7021b0, 92), (0x70220c, 224), (0x7022ec, 276), (0x702400, 68)
  , (0x702480, 768), (0x702780, 40), (0x702858, 260), (0x702c70, 448), (0x702e30, 1892), (0x703594, 1176), (0x703bdc, 728), (0x703eb4, 116), (0x703f28, 108), (0x703f94, 128)
  , (0x7040a8, 716), (0x704838, 988), (0x705688, 64), (0x7084d4, 64), (0x708514, 64), (0x709120, 624), (0x7097b8, 672), (0x709690, 296), (0x709a58, 100), (0x709abc, 64)
  , (0x70707c, 164), (0x707d14, 1452), (0x709da8, 16), (0x709dd8, 28), (0x70a31c, 448), (0x70a5b4, 64), (0x70e650, 20), (0x70e748, 52), (0x70e77c, 216), (0x70e854, 48) ]

-- | `Answers` is what the unit's question gives; stock has no such entry.
data Expected = Taken | AsStock | Answers Word32 deriving (Eq, Show)

-- | @caseLast@ is the path without its extension that the unit holds as the last picture file created.
data Case = Case {caseName :: String, casePath :: String, caseMode :: Char, caseLast :: String, caseExpected :: Expected}

cases :: [Case]
cases =
  [ Case "create over a picture" "A:\\DCIM\\100_FUJI\\DSCF0001.RAF" 'w' "" Taken
  , Case "create over a picture, the other create mode" "A:\\DCIM\\100_FUJI\\DSCF0001.RAF" 's' "" Taken
  , Case "create over another spelling" "A:\\DCIM\\100_FUJI\\DSCF0002.JPG" 'w' "" Taken
  , Case "create under a free name" "A:\\DCIM\\100_FUJI\\DSCF0003.JPG" 'w' "" AsStock
  , Case "create over a file outside DCIM" "A:\\CONTIG.BIN" 'w' "" AsStock
  , Case "open to read" "A:\\DCIM\\100_FUJI\\DSCF0001.RAF" 'r' "" AsStock
  , Case "open to read a missing file" "A:\\DCIM\\100_FUJI\\DSCF0009.JPG" 'r' "" AsStock
  , Case "create of the partner of a RAW" "A:\\DCIM\\100_FUJI\\DSCF0001.JPG" 'w' "" Taken
  , Case "create of the partner of another spelling's JPEG" "A:\\DCIM\\100_FUJI\\DSCF0002.RAF" 'w' "" Taken
  , Case "the same picture's second file" "A:\\DCIM\\100_FUJI\\DSCF0001.JPG" 'w' "A:\\DCIM\\100_FUJI\\DSCF0001" AsStock
  , Case "the same picture's second file over a taken name" "A:\\DCIM\\100_FUJI\\DSCF0001.RAF" 'w' "A:\\DCIM\\100_FUJI\\DSCF0001" Taken
  , Case "create of a movie beside a RAW" "A:\\DCIM\\100_FUJI\\DSCF0001.MOV" 'w' "" AsStock
  , Case "ask for a taken name" "A:\\DCIM\\100_FUJI\\DSCF0001.RAF" '?' "" (Answers 21)
  , Case "ask for a partner's name" "A:\\DCIM\\100_FUJI\\DSCF0001.JPG" '?' "" (Answers 21)
  , Case "ask for a free name" "A:\\DCIM\\100_FUJI\\DSCF0003.JPG" '?' "" (Answers 0)
  , Case "ask in a missing folder" "A:\\DCIM\\777_FUJI\\DSCF0001.JPG" '?' "" (Answers 0) ]

pathText, scratch, table, buffer :: Word32
pathText = 0xd1e000
scratch = 0xd20000
table = 0xd21000
buffer = 0xd22000

openScenario :: B.ByteString -> Unit -> Role -> Case -> Scenario
openScenario card unit role test = Scenario "open" 0x705734 regions [stockMount, call] [] [] Nothing
  where
    call = case (caseExpected test, role) of
      (Answers _, Owned _ _) -> Call (unitQuestion unit) [pathText] [] True
      (Answers _, Stock) -> Call 0x701634 [pathText, fromIntegral (fromEnum 'r'), 1, 0] [] True
      _ -> Call 0x701634 [pathText, fromIntegral (fromEnum (caseMode test)), 1, 0] [] True
    regions = [entry | entry <- stockRegions, dataName entry /= "handles"] ++
      [ region "card" cardBase card, region "path" pathText (C.pack (casePath test ++ replicate (0x30 - length (casePath test)) '\0'))
      , region "handles" 0xd13000 (words32le [maxBound, table, 0x40, 0, buffer, 0x200] <> zeros 0xde8)
      , region "scratch" scratch (zeros 0x100), region "cluster-list" table (zeros 0x40), region "file-buffer" buffer (zeros 0x200)
      , region "scratch-pointer" 0x93ad94 (word32le scratch), region "open-files" 0x93a914 (zeros 4), region "list-bytes" 0x917ff4 (word32le 0x40)
      , region "drive-a" 0x918848 (word32le 0x41), region "drive-b" 0x9188b8 (zeros 4), region "drive-c" 0x918928 (zeros 4)
      , region "allocation" 0x955930 (zeros 0x2c), region "guard" (unitGuard unit) (zeros 4 <> B.take 32 (C.pack (caseLast test) <> zeros 32)) ]

data Answer = Answer {answerStop :: Maybe String, answerResult :: Word32, answerCard :: B.ByteString} deriving (Eq)

answer :: Observation -> Answer
answer observation = Answer stopped (result 1 observation) (memory cardBase observation)
  where stopped = if observationRunnerStatus observation == "returned" then Nothing else Just (observationRunnerStatus observation ++ " " ++ unwords (take 2 (observationMismatches observation)))

judge :: B.ByteString -> Expected -> Answer -> Answer -> Bool
judge card expected stock owned = answerStop stock == Nothing && answerStop owned == Nothing && case expected of
  Taken -> answerResult stock == 0 && answerResult owned == 21 && answerCard owned == card
  AsStock -> owned == stock
  Answers status -> answerResult owned == status && answerCard owned == card

main :: IO ()
main = getArgs >>= \arguments -> case arguments of
  [runner, imagePath, cardsPath, unitPath, controlPath, output] -> do
    exists <- doesPathExist output
    unless (not exists) (fail "output exists")
    image4 <- B.readFile imagePath
    owned <- loadUnit "owned" unitPath
    control <- loadUnit "stock-search-only" controlPath
    cards <- readFile (cardsPath </> "cards.tsv") >>= either fail pure . parseCards
    rows <- fmap concat $ forM cards $ \card -> do
      bytes <- B.readFile (cardsPath </> (cardName card ++ ".img"))
      let run unit role = do
            let directory = output </> cardName card
            createDirectoryIfMissing True directory
            map answer <$> runRole runner directory (codeFor card unit) (imageFor card image4 (case role of Stock -> Nothing; Owned _ _ -> Just unit)) role
              [(openScenario bytes unit role test) {scenarioName = "case-" ++ show index} | (index, test) <- zip [0 :: Int ..] cases]
      stocks <- run owned Stock
      owneds <- run owned (Owned "owned" (unitElf owned))
      controls <- run control (Owned (unitName control) (unitElf control))
      pure [(card, bytes, test, stock, mine, wrong) | (test, stock, mine, wrong) <- zip4' cases stocks owneds controls]
    let verdicts = [(row, judge bytes (caseExpected test) stock mine) | row@(_, bytes, test, stock, mine, _) <- rows]
        caught = [cardName card ++ ": " ++ caseName test | (card, bytes, test, stock, _, wrong) <- rows, not (judge bytes (caseExpected test) stock wrong)]
        shown bytes one = fromMaybe (show (answerResult one) ++ (if answerCard one == bytes then ", card unchanged" else ", card changed " ++ take 12 (sha256Hex (sha256 (answerCard one))))) (answerStop one)
        report :: Value
        report = object
          [ "suite" .= ("card-create" :: String), "passed" .= (all snd verdicts && not (null caught)), "control_caught_by" .= caught
          , "cases" .= [object ["case" .= (cardName card ++ ": " ++ caseName test), "expected" .= show (caseExpected test), "passed" .= ok, "stock" .= shown bytes stock, "owned" .= shown bytes mine, "control" .= shown bytes wrong]
              | ((card, bytes, test, stock, mine, wrong), ok) <- verdicts] ]
    BL.writeFile (output </> "report.json") (encode report)
    lookupEnv "XM1_RUN_RESULT" >>= mapM_ (\directory -> BL.writeFile (directory </> "card-create.json") (encode report))
    forM_ verdicts $ \((card, bytes, test, stock, mine, _), ok) ->
      putStrLn ((if ok then "ok    " else "WRONG ") ++ cardName card ++ ": " ++ caseName test ++ " | stock " ++ shown bytes stock ++ " | owned " ++ shown bytes mine)
    putStrLn (show (length verdicts) ++ " checks, " ++ show (length (filter (not . snd) verdicts)) ++ " failed; the control is caught by " ++ show (length caught))
    unless (all snd verdicts && not (null caught)) exitFailure
  _ -> fail "usage: card-create-suite RUNNER IMAGE4 CARDS UNIT_ELF CONTROL_ELF OUTPUT"
  where
    zip4' (a : as) (b : bs) (c : cs) (d : ds) = (a, b, c, d) : zip4' as bs cs ds
    zip4' _ _ _ _ = []
