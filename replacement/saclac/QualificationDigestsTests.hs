module Main (main) where

import qualified Crypto.Hash.SHA256 as SHA256
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as BL
import qualified FujiAF.Host as H
import Numeric (showHex)
import System.Environment (getArgs)

expected :: [(String, String)]
expected =
  [ ( "saclac-image.elf"
    , "66c7c561cd3ee9de7ebbc40f9452dc2b4c404927656ee6b0d42397c1329ff0c7"
    )
  , ( "saclac-image.symbols"
    , "b89bfbee40e590854dcae7e15957d71a998d5a38b9251ef6bb89be6fd1be3f34"
    )
  , ( "saclac-image-wrong-driver-store.symbols"
    , "b89bfbee40e590854dcae7e15957d71a998d5a38b9251ef6bb89be6fd1be3f34"
    )
  , ( "saclac-image-wrong-wake-publication.symbols"
    , "b89bfbee40e590854dcae7e15957d71a998d5a38b9251ef6bb89be6fd1be3f34"
    )
  ]

main :: IO ()
main = do
  paths <- getArgs
  H.ensure (length paths == length expected) "expected four artifact paths"
  mapM_ check (zip expected paths)
  where
    check ((label, want), path) = do
      got <- hexDigest <$> BL.readFile path
      H.ensure (got == want) (label ++ " digest " ++ got ++ " /= " ++ want)

hexDigest :: BL.ByteString -> String
hexDigest = concatMap byte . B.unpack . SHA256.hashlazy
  where
    byte value =
      let digits = showHex value ""
      in if length digits == 1 then '0' : digits else digits
