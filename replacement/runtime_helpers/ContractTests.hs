module Main (main) where

import Control.Monad (unless)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import Data.Either (isLeft, isRight)
import Replacement.RuntimeHelpers.Contract
import System.Environment (getArgs)
import System.Exit (exitFailure)

main :: IO ()
main = do
  contracts <- getArgs >>= mapM B.readFile
  let failed = concat (zipWith checked [minBound .. maxBound] contracts) ++ concatMap branches (take 1 contracts)
  mapM_ putStrLn failed
  unless (length contracts == length [minBound .. maxBound :: Image] && null failed) exitFailure

-- | Which words 'interiorBranches' reports, over image 4's contract.
branches :: B.ByteString -> [String]
branches bytes = case parseContract Image4 bytes of
  Left problem -> [problem]
  Right contract ->
    let quiet = B.replicate 0x89d000 0
        placed at word = either error id (overlay 0 quiet [(at, B.pack [fromIntegral (word `div` 256 ^ index) | index <- [0 .. 3 :: Int]])])
        foundIn selection at word = map branchTarget (interiorBranches selection Image4 contract (placed at (word :: Integer)))
        found = foundIn EveryHelper
     in [ name
        | (name, False) <-
            [ ("a call of an entry is no interior branch", null (found 0x722ff8 0xebfffc15))
            , ("a call past an entry is found", found 0x722ff8 0xebfffc16 == [0x722058])
            , ("a conditional forward branch into a body is found", found 0x721000 0x0a0002c0 == [0x721b08])
            , ("a state-changing call of an entry is found", found 0x722ff8 0xfafffc15 == [0x722054])
            , ("a branch between owned helpers is not reported", null (found 0x722054 0xea000001))
            , ("in the fallback, an owned helper's branch into a kept one is found", foundIn WithoutEarlyHelpers 0x722178 0xeaffffb6 == [0x722058])
            , ("in the fallback, a kept helper's branch into an owned one is found", foundIn WithoutEarlyHelpers 0x722054 0xea000048 == [0x72217c])
            , ("in the fallback, a branch into a kept helper from outside is not reported", null (foundIn WithoutEarlyHelpers 0x722ff8 0xebfffc16))
            , ("a fallback that divides ldivmod from uldivmod is refused", isLeft (parseContract Image4 (divided bytes)))
            ]
        ]

-- | The contract with ldivmod owned in the fallback.
divided :: B.ByteString -> B.ByteString
divided contract = before <> B.drop (B.length mark) after
  where
    (_, ldivmod) = B.breakSubstring (C.pack "\"xm1_rt_ldivmod\"") contract
    mark = C.pack "\"fallback\": \"stock\","
    (upTo, after) = B.breakSubstring mark ldivmod
    before = B.take (B.length contract - B.length ldivmod) contract <> upTo

checked :: Image -> B.ByteString -> [String]
checked image source = case parseContract image source of
  Left problem -> [imageName image ++ ": " ++ problem]
  Right contract -> [imageName image ++ ": " ++ name | (name, False) <- checks contract]
  where
    base = fromIntegral (imageBase image)
    stock = B.pack (take (lastByte + 0x80 - base) (cycle [0 .. 250]))
    parent = B.replicate base 0 <> stock
    linked = [B.replicate (extentBytes (runExtent run)) 0xe7 | run <- runs image]
    flipped at bytes = let (before, rest) = B.splitAt at bytes in before <> B.map (+ 1) (B.take 1 rest) <> B.drop 1 rest
    lastByte = fromIntegral (extentEnd (runExtent (last (runs image)))) - 1
    beside = lastByte + 1
    stage selection contract = replaceRuns selection image contract stock parent linked >>= overlay 0 parent . map (\(at, _, new) -> (at, new))
    checks contract =
      [ ("a parent with stock runs takes the linked bytes", fmap (B.index `flip` lastByte) written == Right 0xe7)
      , ("the byte after a run stays", fmap (B.index `flip` beside) written == Right (B.index parent beside))
      , ("a parent changed inside any run is refused", all (\run -> isLeft (replace stock (flipped (fromIntegral (extentStart (runExtent run))) parent) linked)) (runs image))
      , ("a parent changed beside a run is taken", isRight (replace stock (flipped beside parent) linked))
      , ("a short run is refused", isLeft (replace stock parent (map (B.drop 4) linked)))
      , ("a missing run is refused", isLeft (replace stock parent (drop 1 linked)))
      , ("the fallback keeps stock in exactly the extents it declares", all (keepsOnlyEarly contract) (contractHelpers contract))
      ]
      where
        replace = replaceRuns EveryHelper image contract
        written = stage EveryHelper contract
    keepsOnlyEarly contract helper = case stage WithoutEarlyHelpers contract of
      Left _ -> False
      Right staged -> and
        [ slice staged == if helperFallback helper == FallbackStock then slice parent else B.replicate (extentBytes extent) 0xe7
        | extent <- helperExtents helper, let slice = B.take (extentBytes extent) . B.drop (fromIntegral (extentStart extent)) ]
