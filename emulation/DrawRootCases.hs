{-# LANGUAGE GHC2021 #-}
{-# LANGUAGE OverloadedStrings #-}
-- | Differential cases for the owned draw root (`draw_root` in replacement/render_adapter/pane.rs) against stock
-- `0x0115815c`. Stock's preparation `0x01166200` executes in both roles and PaneDrawerCases' pane model judges both
-- runs. A class is a caller with the root it passes, a preparation kind and a page state. The roots no caller of the
-- draw root passes enter the pane `0x011662a0` itself, against the owned pane drawer. `coverage.json` holds each
-- class's coverage of the draw root, the preparation and the pane's title and tab rail.
module DrawRootCases (main) where

import Control.Monad (forM, forM_, unless)
import Data.Aeson (Value, object, (.=))
import Data.Bits (shiftR, testBit)
import qualified Data.ByteString as B
import Data.List (isPrefixOf)
import Data.Word (Word32)
import Emulation.Coverage (ExtentObservation (..), Observation (..), parseObservation)
import Emulation.NativeCase (runCase)
import Emulation.RenderCases (addressText)
import FujiAF.Host (ensure, get, str)
import FujiAF.JSON (encodeCanonical)
import PaneDrawerCases (Entry (..), Scenario (..), base, digest, emit, loadCandidate, rootScenarios, scenarios)
import System.Directory (createDirectoryIfMissing, makeAbsolute)
import System.Environment (getArgs)
import System.FilePath ((</>), takeDirectory)

-- | The calls returning to `0x011240f8` and `0x01124ad0` pass roots 1 (SHOOTING MENU) and 63 (SET-UP 1, also on the
-- return from DATE/TIME).
callers :: [(Word32, Word32)]
callers = [(0x011240f8, 1), (0x01124ad0, 63)]

-- | Every kind with its own arm of the preparation's switch, plus a default below and above the table.
kinds :: [Word32]
kinds = [0, 1, 2, 3, 7, 8, 9, 13, 16, 17]

classes :: [(Entry, Scenario)]
classes =
  [ (DrawRootEntry caller k, base {root = r}) | (caller, r) <- callers, k <- kinds ] ++
  [ (DrawRootEntry caller 0, s {root = r}) | (caller, r) <- callers, s <- rows ++ rootScenarios [r] ] ++
  [ (PaneEntry, s) | s <- rootScenarios [42, 43, 96, 7, 67] ]
  where rows = [s | s <- scenarios, "root-n" `isPrefixOf` name s]

data Extent = Extent { extentName :: String, extentBase :: Word32, extentWords :: Int, extentSkip :: [Int] }

-- | The pane's title switch and tab rail, `0x01166bac` up to the arrows at `0x0116705c`; the preparation's jump table
-- is data.
extents :: [Extent]
extents =
  [ Extent "draw-root" 0x0115815c 11 []
  , Extent "prepare" 0x01166200 40 [6 .. 21]
  , Extent "pane-title-and-tabs" 0x01166bac ((0x0116705c - 0x01166bac) `div` 4) [] ]

data Bits = Bits { executed :: [Bool], passed :: [Bool], failed :: [Bool] }

-- | The extent's bits from the stock report's function rows; none executed when no row declares it.
extentBits :: Observation -> Extent -> IO Bits
extentBits observation extent = do
  let at = extentBase extent
      containing r = extentObservationBase r <= at && at < extentObservationBase r + extentObservationBytes r
      none = replicate (extentWords extent) False
  case filter containing (observationExtents observation) of
    [] -> pure (Bits none none none)
    [row] -> do
      let first = fromIntegral (at - extentObservationBase row) `div` 4
          bit bitmap i = i `div` 8 < B.length bitmap && testBit (B.index bitmap (i `div` 8)) (i `mod` 8)
          expand bitmap = [bit bitmap (first + i) | i <- [0 .. extentWords extent - 1]]
      pure (Bits (expand (extentObservationExecuted row)) (expand (extentObservationPassed row)) (expand (extentObservationFailed row)))
    _ -> fail ("stock report has overlapping rows over " ++ extentName extent)

className :: (Entry, Scenario) -> String
className (DrawRootEntry caller k, s) = addressText caller ++ "-k" ++ show k ++ "-" ++ name s
className (PaneEntry, s) = name s

main :: IO ()
main = do
  args <- getArgs
  (imagePath, destination, binary, symbols, paneBinary, paneSymbols, frame, runner) <- case args of
    ["--image", i, "--output", o, "--candidate", c, "--symbols", n, "--pane-candidate", pc, "--pane-symbols", pn, "--frame-bytes", f, "--runner", r] -> pure (i, o, c, n, pc, pn, f, r)
    _ -> fail "usage: draw-root-cases --image IMAGE6 --output DIRECTORY --candidate IMAGE --symbols NM-SYMBOLS --pane-candidate IMAGE --pane-symbols NM-SYMBOLS --frame-bytes N --runner NATIVE-RUNNER"
  image <- B.readFile imagePath
  ensure (digest image == "ee211bdaad39005b4f72e3443a76ca194905381a967cab787d6a4ef14e2d889d") "image6 SHA256 differs"
  image5 <- B.readFile (takeDirectory (takeDirectory imagePath) </> "lz" </> "id5-00bf1a00.bin")
  ensure (digest image5 == "3cd501c07533938ae4d9347616986fd1649005a588c36b5abf05e36ef4fd892a") "image5 SHA256 differs"
  candidate <- loadCandidate "owned_draw_root" binary symbols frame
  paneCandidate <- loadCandidate "owned_pane_drawer" paneBinary paneSymbols frame
  output <- makeAbsolute destination
  forM_ ["stock", "owned"] (createDirectoryIfMissing True . (output </>))
  covered <- forM classes $ \c@(entry, s) -> do
    let owned = case entry of PaneEntry -> paneCandidate; DrawRootEntry {} -> candidate
    paths <- sequence [emit (output </> "stock") image image5 entry Nothing s, emit (output </> "owned") image image5 entry (Just owned) s]
    reports <- forM paths $ \path -> do
      (_, result) <- runCase runner path
      B.writeFile (path ++ ".report") (encodeCanonical result)
      unless (str (get result "status") == "passed") (fail (path ++ ": " ++ str (get result "status")))
      pure result
    stock <- case reports of
      [stock, _] -> pure stock
      _ -> fail "two runs expected"
    observation <- either fail pure (parseObservation (encodeCanonical stock))
    bits <- mapM (extentBits observation) extents
    pure (c, bits)
  let wordAt extent i = let o = fromIntegral (extentBase extent - 0x01100000) + 4 * i in sum [fromIntegral (B.index image (o + k)) * 256 ^ k | k <- [0 .. 3]] :: Word32
      instruction extent i = i `notElem` extentSkip extent
      conditional extent i = instruction extent i && wordAt extent i `shiftR` 28 < 0xe
      address extent i = addressText (extentBase extent + 4 * fromIntegral i)
      union n pick = foldr1 (zipWith (||)) [pick (bits !! n) | (_, bits) <- covered]
      gaps = [ (extent, [address extent i | (i, False) <- zip [0 ..] (union n executed), instruction extent i]
                      , [address extent i | (i, (p, f)) <- zip [0 ..] (zip (union n passed) (union n failed)), conditional extent i, not (p && f)])
             | (n, extent) <- zip [0 ..] extents ]
      classReport (c, bits) = object
        [ "class" .= className c
        , "extents" .= [ object [ "extent" .= extentName extent, "executed_words" .= length (filter id (executed b))
                                , "conditions_both_ways" .= length [() | (i, (p, f)) <- zip [0 ..] (zip (passed b) (failed b)), conditional extent i, p && f] ]
                       | (extent, b) <- zip extents bits ] ]
      summary :: Value
      summary = object
        [ "classes" .= map classReport covered
        , "extents" .= [ object [ "extent" .= extentName extent, "base" .= addressText (extentBase extent), "words" .= extentWords extent
                                , "unexecuted" .= unexecuted, "one_sided_conditions" .= oneSided ]
                       | (extent, unexecuted, oneSided) <- gaps ] ]
  B.writeFile (output </> "coverage.json") (encodeCanonical summary)
  forM_ gaps $ \(extent, unexecuted, oneSided) ->
    unless (null unexecuted && null oneSided) (fail (extentName extent ++ " unexecuted: " ++ unwords unexecuted ++ "; one-sided: " ++ unwords oneSided))
  putStrLn (show (length covered) ++ " draw-root classes, stock and owned passed; every instruction of " ++ unwords (map extentName extents) ++ " executed with each condition both ways")
